import { connect, disconnect, errorText, listProfiles, type Profile, type Status } from "../api";
import { esc, icon, latencyLabel, stateLabel, STATE_TAG } from "../format";
import { t } from "../i18n";

export interface View {
  update(): void;
}

function latencyRow(status: Status): string {
  if (status.state !== "connected") return "";
  const label = latencyLabel(status);
  const text =
    label ?? (status.latency_state === "unavailable" ? t("status.latencyUnavailable") : t("status.latencyPending"));
  return `<div><dt>${t("status.rowLatency")}</dt><dd>${esc(text)}</dd></div>`;
}

export function mountStatus(root: HTMLElement, getStatus: () => Status | null): View {
  root.innerHTML = `
    <div class="sj-view">
      <div class="sj-view-head"><h2>${t("status.title")}</h2></div>
      <div></div>
      <div class="sj-view-body">
      <div class="sj-group" style="padding:var(--jk-space-4);display:grid;gap:var(--jk-space-4)">
        <dl class="jk-rows" id="st-rows"></dl>
        <div id="st-error"></div>
        <div class="jk-field" style="max-width:360px">
          <label class="jk-label" for="st-profile">${t("status.profileLabel")}</label>
          <select class="jk-select sj-in" id="st-profile"></select>
          <p class="jk-error" id="st-profile-error" hidden>${icon("info", "jk-i-s")} <span></span></p>
        </div>
        <div style="display:flex;gap:8px">
          <button type="button" class="jk-btn" id="st-connect">${icon("link")} ${t("status.connect")}</button>
          <button type="button" class="jk-btn" id="st-disconnect">${icon("close")} ${t("status.disconnect")}</button>
        </div>
      </div>
      </div>
    </div>`;

  const rows = root.querySelector<HTMLElement>("#st-rows")!;
  const errorBox = root.querySelector<HTMLElement>("#st-error")!;
  const select = root.querySelector<HTMLSelectElement>("#st-profile")!;
  const profileError = root.querySelector<HTMLElement>("#st-profile-error")!;
  const connectButton = root.querySelector<HTMLButtonElement>("#st-connect")!;
  const disconnectButton = root.querySelector<HTMLButtonElement>("#st-disconnect")!;
  let profiles: Profile[] = [];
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
      const selected = select.value;
      select.innerHTML = profiles.length
        ? profiles.map((p) => `<option value="${esc(p.id)}">${esc(p.name)}</option>`).join("")
        : `<option value="">${t("status.noProfiles")}</option>`;
      if (profiles.some((p) => p.id === selected)) select.value = selected;
      showProfileError(profiles.length ? "" : t("status.addProfileHint"));
    } catch (e) {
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
    errorBox.innerHTML = messages
      .map(
        (m) =>
          `<div class="jk-callout jk-callout-error" role="alert"><span class="jk-callout-badge">${icon("alert")}</span><b>${esc(m)}</b></div>`,
      )
      .join("");
    const busy = status.state === "connecting";
    const idle = status.state === "disconnected";
    connectButton.disabled = busy;
    disconnectButton.disabled = idle;
    // 브랜드 초록 주 버튼은 '연결됨'으로 읽히므로 실제로 연결된 동안에만 쓴다.
    connectButton.classList.toggle("jk-btn-primary", status.state === "connected");
  };

  void loadProfiles().then(render);
  select.addEventListener("focus", () => void loadProfiles());
  return { update: render };
}
