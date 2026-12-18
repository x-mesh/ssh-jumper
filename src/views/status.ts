import { connect, disconnect, errorText, listProfiles, listSshHosts, type Profile, type Status } from "../api";
import { esc, icon, latencyLabel, stateLabel, STATE_TAG } from "../format";
import { t } from "../i18n";

export interface View {
  update(): void;
}

export interface StatusOptions {
  /** 프로필 목록을 읽은 뒤 이 프로필로 바로 연결한다. */
  connectId?: string;
  /** 새 프로필 만들기로 옮긴다. host는 미리 채울 ssh 별칭이고, 빈 문자열이면 채우지 않는다. */
  onNewProfile: (host: string) => void;
}

/** 960×640 창에서 빈 상태 카드가 스크롤 없이 보이는 호스트 버튼 수. 나머지는 프로필 화면의 목록에서 고른다. */
const MAX_START_HOSTS = 8;

function latencyRow(status: Status): string {
  if (status.state !== "connected") return "";
  const label = latencyLabel(status);
  const text =
    label ?? (status.latency_state === "unavailable" ? t("status.latencyUnavailable") : t("status.latencyPending"));
  return `<div><dt>${t("status.rowLatency")}</dt><dd>${esc(text)}</dd></div>`;
}

export function mountStatus(root: HTMLElement, getStatus: () => Status | null, options: StatusOptions): View {
  root.innerHTML = `
    <div class="sj-view">
      <div class="sj-view-head"><h2>${t("status.title")}</h2></div>
      <div></div>
      <div class="sj-view-body">
      <div class="sj-group" style="padding:var(--jk-space-4);display:grid;gap:var(--jk-space-4)">
        <dl class="jk-rows" id="st-rows"></dl>
        <div id="st-error"></div>
        <div id="st-start" hidden></div>
        <div id="st-controls" style="display:grid;gap:var(--jk-space-4)">
          <div class="jk-field" style="max-width:360px">
            <label class="jk-label" for="st-profile">${t("status.profileLabel")}</label>
            <div style="display:flex;gap:8px">
              <select class="jk-select sj-in" id="st-profile"></select>
              <button type="button" class="jk-btn jk-btn-icon" id="st-new" aria-label="${esc(t("status.newProfile"))}" title="${esc(t("status.newProfile"))}">${icon("plus")}</button>
            </div>
            <p class="jk-error" id="st-profile-error" hidden>${icon("info", "jk-i-s")} <span></span></p>
          </div>
          <div style="display:flex;gap:8px">
            <button type="button" class="jk-btn" id="st-connect">${icon("link")} ${t("status.connect")}</button>
            <button type="button" class="jk-btn" id="st-disconnect">${icon("close")} ${t("status.disconnect")}</button>
          </div>
        </div>
      </div>
      </div>
    </div>`;

  const rows = root.querySelector<HTMLElement>("#st-rows")!;
  const errorBox = root.querySelector<HTMLElement>("#st-error")!;
  const start = root.querySelector<HTMLElement>("#st-start")!;
  const controls = root.querySelector<HTMLElement>("#st-controls")!;
  const select = root.querySelector<HTMLSelectElement>("#st-profile")!;
  const profileError = root.querySelector<HTMLElement>("#st-profile-error")!;
  const connectButton = root.querySelector<HTMLButtonElement>("#st-connect")!;
  const disconnectButton = root.querySelector<HTMLButtonElement>("#st-disconnect")!;
  let profiles: Profile[] = [];
  let profilesLoaded = false;
  let hosts: string[] = [];
  let actionError = "";

  const showProfileError = (message: string) => {
    profileError.hidden = message === "";
    profileError.querySelector("span")!.textContent = message;
    if (message !== "") select.setAttribute("aria-invalid", "true");
    else select.removeAttribute("aria-invalid");
  };

  const loadProfiles = async () => {
    try {
      profiles = await listProfiles();
      profilesLoaded = true;
      const selected = select.value;
      select.innerHTML = profiles.length
        ? profiles.map((p) => `<option value="${esc(p.id)}">${esc(p.name)}</option>`).join("")
        : `<option value="">${t("status.noProfiles")}</option>`;
      if (profiles.some((p) => p.id === selected)) select.value = selected;
      showProfileError("");
    } catch (e) {
      profilesLoaded = false;
      showProfileError(t("status.loadFailed", { error: errorText(e) }));
    }
  };

  const run = async (action: () => Promise<void>) => {
    connectButton.disabled = true;
    disconnectButton.disabled = true;
    actionError = "";
    try {
      await action();
    } catch (e) {
      actionError = errorText(e);
    }
    render();
  };

  connectButton.addEventListener("click", () => {
    if (!select.value) {
      showProfileError(t("status.pickProfile"));
      return;
    }
    void run(() => connect(select.value));
  });
  disconnectButton.addEventListener("click", () => void run(() => disconnect()));
  root.querySelector("#st-new")!.addEventListener("click", () => options.onNewProfile(""));
  start.addEventListener("click", (ev) => {
    const btn = (ev.target as HTMLElement).closest<HTMLElement>("[data-host]");
    if (btn) options.onNewProfile(btn.dataset.host ?? "");
  });

  const renderStart = () => {
    const shown = hosts.slice(0, MAX_START_HOSTS);
    const hostButtons = shown.length
      ? `<p class="jk-hint">${t("status.emptyHosts")}</p>
         <div style="display:flex;flex-wrap:wrap;justify-content:center;gap:8px">
           ${shown.map((h) => `<button type="button" class="jk-btn jk-btn-soft sj-mono" data-host="${esc(h)}">${esc(h)}</button>`).join("")}
         </div>
         ${hosts.length > shown.length ? `<p class="jk-hint">${t("status.emptyMore", { n: hosts.length - shown.length })}</p>` : ""}`
      : "";
    start.innerHTML = `
      <div class="jk-empty" style="padding:var(--jk-space-3) var(--jk-space-5)">
        ${icon("layers")}
        <b>${t("status.emptyTitle")}</b>
        <p style="margin:0">${t(shown.length ? "status.emptyBody" : "status.emptyBodyNoHosts")}</p>
        ${hostButtons}
        <button type="button" class="jk-btn" data-host="">${icon("plus")} ${t("status.emptyCreate")}</button>
      </div>`;
  };

  const render = () => {
    const status = getStatus();
    if (!status) return;
    const name = profiles.find((p) => p.id === status.profile_id)?.name ?? t("common.none");
    rows.innerHTML = `
      <div><dt>${t("status.rowState")}</dt><dd><span class="jk-tag ${STATE_TAG[status.state]}">${stateLabel(status.state)}</span></dd></div>
      <div><dt>${t("status.rowProfile")}</dt><dd>${esc(name)}</dd></div>
      ${latencyRow(status)}
      <div><dt>${t("status.rowRetry")}</dt><dd>${status.state === "reconnecting" ? `${status.reconnect_attempt}/${status.reconnect_max}` : t("common.none")}</dd></div>`;
    const messages = [status.state === "error" || status.message ? status.message : null, actionError || null].filter(
      (m): m is string => !!m,
    );
    const pfWarning = status.pf_warning
      ? `<div class="jk-callout jk-callout-error" role="alert"><span class="jk-callout-badge">${icon("alert")}</span><b>${t("status.pfTitle")}</b><p>${esc(status.pf_warning)}</p></div>`
      : "";
    errorBox.innerHTML =
      pfWarning +
      messages
        .map(
          (m) =>
            `<div class="jk-callout jk-callout-error" role="alert"><span class="jk-callout-badge">${icon("alert")}</span><b>${esc(m)}</b></div>`,
        )
        .join("");
    // 연결이 남아 있으면 끊을 수 있어야 하므로, 시작 안내는 연결이 없을 때만 컨트롤을 대신한다.
    const firstRun = profilesLoaded && profiles.length === 0 && status.state === "disconnected";
    if (firstRun && start.hidden) renderStart();
    start.hidden = !firstRun;
    controls.hidden = firstRun;
    const busy = status.state === "connecting";
    const idle = status.state === "disconnected";
    connectButton.disabled = busy;
    disconnectButton.disabled = idle;
    // 브랜드 초록 주 버튼은 '연결됨'으로 읽히므로 실제로 연결된 동안에만 쓴다.
    connectButton.classList.toggle("jk-btn-primary", status.state === "connected");
  };

  void listSshHosts(null)
    .then((list) => {
      hosts = list;
      if (!start.hidden) renderStart();
    })
    // 호스트 목록은 빠른 시작용일 뿐이라, 못 읽으면 '직접 만들기'만 보여준다.
    .catch(() => {});

  void loadProfiles().then(() => {
    const id = options.connectId;
    if (id && profiles.some((p) => p.id === id)) {
      select.value = id;
      void run(() => connect(id));
      return;
    }
    render();
  });
  select.addEventListener("focus", () => void loadProfiles());
  return { update: render };
}
