import {
  errorText,
  getCurrentNetwork,
  getHelperStatus,
  getLoginItem,
  getAppVersion,
  getSettings,
  listProfiles,
  MAX_RETRIES_LIMIT,
  resolveSshHost,
  saveSettings,
  setLoginItem,
  uninstallHelper,
  type AppSettings,
  type AutoConnectMode,
  type CurrentNetwork,
  type Forward,
  type HelperStatus,
  type LanguageSetting,
  type LoginItemStatus,
  type OnExhausted,
  type Profile,
  type Status,
} from "../api";
import { esc, icon, stateLabel, STATE_TAG } from "../format";
import { loadLang, t } from "../i18n";
import type { View } from "./status";

const NETWORK_REFRESH_MS = 5000;
const NODE_MIN_W = 132;
const NODE_MAX_W = 188;
const COL_GAP = 28;
const MAC_W = 104;
const ROW_GAP = 20;
const LINE_H = 18;
const BASE_H = 44;
const MAC_H = 64;
const MAP_PAD = 12;
/** 상태 태그(22px)가 들어가는 줄이 일반 줄(18px)보다 높은 만큼 */
const TAG_EXTRA = 4;

interface Hop {
  label: string;
  /** 프로필에 적지 않고 ssh 설정의 ProxyJump에서 읽었다. */
  fromConfig: boolean;
}

interface MapNode {
  w?: number;
  x: number;
  y: number;
  h: number;
  html: string;
  cls: string;
}

const exhaustedHelpText = (value: OnExhausted): string =>
  value === "release" ? t("settings.exhaustedHelpRelease") : t("settings.exhaustedHelpBlock");

// 암호 창이 떠 있는 동안 화면을 옮기거나 언어를 바꿔 다시 마운트해도 제거를 두 번 요청하지 않게 뷰 밖에 둔다.
let helperRemoval: Promise<HelperStatus> | null = null;

const nodeHeight = (lines: number) => BASE_H + lines * LINE_H;

function forwardText(f: Forward): string {
  const loopback = f.bind_addr === "127.0.0.1" || f.bind_addr === "localhost";
  const listen = loopback ? `:${f.listen_port}` : `${f.bind_addr}:${f.listen_port}`;
  const dest = `${f.dest_host ?? ""}:${f.dest_port ?? ""}`;
  if (f.kind === "local") return `L ${listen} → ${dest}`;
  if (f.kind === "remote") return t("map.fwdRemote", { listen, dest });
  return `SOCKS ${listen}`;
}

interface Line {
  html: string;
  /** 잘렸을 때 툴팁으로 보여 줄 전체 글자 */
  text: string;
}

const line = (text: string, cls = ""): Line => ({
  html: cls ? `<span class="${cls}">${esc(text)}</span>` : esc(text),
  text,
});

function nodeHtml(iconId: string, title: string, lines: Line[], tag = ""): string {
  return `
    <div class="sj-node-head">${icon(iconId, "jk-i-s")}<b title="${esc(title)}">${esc(title)}</b></div>
    ${lines
      .map((l, i) =>
        i === 0 && tag
          ? `<p class="sj-has-tag" title="${esc(l.text)}"><span class="sj-node-text">${l.html}</span>${tag}</p>`
          : `<p title="${esc(l.text)}">${l.html}</p>`,
      )
      .join("")}`;
}

function edge(x1: number, y1: number, x2: number, y2: number, cls: string): string {
  const dx = (x2 - x1) / 2;
  return `<path class="${cls}" d="M${x1} ${y1} C${x1 + dx} ${y1}, ${x2 - dx} ${y2}, ${x2} ${y2}"/>`;
}

function renderMap(
  profiles: Profile[],
  hops: Map<string, Hop[] | string>,
  status: Status | null,
  available: number,
): string {
  if (!profiles.length) {
    return `<p class="jk-hint">${t("map.empty")}</p>`;
  }
  const hopsOf = (p: Profile): Hop[] => {
    const h = hops.get(p.id);
    return Array.isArray(h) ? h : [];
  };
  const maxHops = Math.max(0, ...profiles.map((p) => hopsOf(p).length));
  const hostCol = maxHops + 1;
  const destCol = maxHops + 2;
  // 창 폭에 맞춰 노드 폭을 정한다. 최소 폭으로도 넘치면 도식 안에서 가로로 스크롤한다.
  const fit = Math.floor((available - MAC_W - COL_GAP * destCol) / destCol);
  const NODE_W = Math.max(NODE_MIN_W, Math.min(NODE_MAX_W, fit));
  const colX = (col: number) => (col === 0 ? 0 : MAC_W + COL_GAP + (col - 1) * (NODE_W + COL_GAP));

  const nodes: MapNode[] = [];
  const paths: string[] = [];
  const firstPoints: { x: number; y: number; cls: string }[] = [];
  let top = 0;

  for (const p of profiles) {
    const active = status?.profile_id === p.id && status.state !== "disconnected";
    const live = active && status?.state === "connected";
    const edgeCls = live ? "is-live" : active ? "is-active" : "is-idle";
    const tag = active
      ? `<span class="jk-tag ${STATE_TAG[status!.state]}">${stateLabel(status!.state)}</span>`
      : `<span class="jk-tag jk-tag-mute">${t("map.idle")}</span>`;

    const destLines = [
      ...p.cidrs.map((c) => (c.enabled ? line(c.cidr, "sj-mono") : line(t("map.cidrOff", { cidr: c.cidr }), "sj-mono sj-off"))),
      ...(p.exclude ?? []).map((c) => line(t("map.excluded", { cidr: c }), "sj-mono sj-off")),
      ...(p.dns?.domains.length
        ? [line(t("map.dns", { domains: p.dns.domains.join(", "), server: p.dns.server }), "sj-mono")]
        : []),
      ...p.forwards.map((f) => line(forwardText(f), "sj-mono")),
    ];
    if (!destLines.length) destLines.push(line(t("map.noDest"), "sj-off"));

    const hopNote = hops.get(p.id);
    const hostLines = [line(t("map.profile", { name: p.name }))];
    if (typeof hopNote === "string") hostLines.push(line(hopNote, "sj-off"));

    const lane: { col: number; h: number; html: string; cls: string }[] = [
      ...hopsOf(p).map((hop, i) => ({
        col: i + 1,
        h: nodeHeight(1),
        html: nodeHtml("link", hop.label, [line(hop.fromConfig ? t("map.hopConfig") : t("map.hop"))]),
        cls: hop.fromConfig ? "is-config" : "",
      })),
      { col: hostCol, h: nodeHeight(hostLines.length) + TAG_EXTRA, html: nodeHtml("globe", p.ssh.host, hostLines, tag), cls: live ? "is-live" : "" },
      { col: destCol, h: nodeHeight(destLines.length), html: nodeHtml("target", t("map.dest"), destLines), cls: "" },
    ];
    const laneH = Math.max(...lane.map((n) => n.h));
    const placed = lane.map((n) => ({ ...n, x: colX(n.col), y: top + (laneH - n.h) / 2 }));
    placed.forEach((n) => nodes.push({ x: n.x, y: n.y, h: n.h, html: n.html, cls: n.cls }));
    const first = placed[0];
    const firstY = first.y + first.h / 2;
    // 경유 호스트가 없는 줄은 경유 칸을 자기 높이에서 가로질러, 다른 줄의 상자 뒤로 지나가지 않게 한다.
    firstPoints.push({ x: colX(1), y: firstY, cls: edgeCls });
    if (first.x > colX(1)) paths.push(`<path class="${edgeCls}" d="M${colX(1)} ${firstY} H${first.x}"/>`);
    for (let i = 1; i < placed.length; i++) {
      const a = placed[i - 1];
      const b = placed[i];
      paths.push(edge(a.x + NODE_W, a.y + a.h / 2, b.x, b.y + b.h / 2, edgeCls));
    }
    top += laneH + ROW_GAP;
  }

  const height = top - ROW_GAP;
  const macY = Math.max(0, (height - MAC_H) / 2);
  nodes.unshift({
    x: 0,
    y: macY,
    h: MAC_H,
    html: nodeHtml("sidebar", t("map.mac"), [line(t("map.macLine"))]),
    cls: "is-root",
    w: MAC_W,
  });
  firstPoints.forEach((f) => paths.unshift(edge(MAC_W, macY + MAC_H / 2, f.x, f.y, f.cls)));
  const width = colX(destCol) + NODE_W;

  return `
    <div class="sj-map-canvas" style="width:${width}px;height:${height}px">
      <svg class="sj-map-lines" width="${width}" height="${height}" aria-hidden="true">${paths.join("")}</svg>
      ${nodes
        .map(
          (n) =>
            `<div class="sj-node ${n.cls}" style="left:${n.x}px;top:${n.y}px;width:${n.w ?? NODE_W}px;height:${n.h}px">${n.html}</div>`,
        )
        .join("")}
    </div>`;
}

export function mountSettings(
  root: HTMLElement,
  getStatus: () => Status | null,
  onLanguageChange: () => void,
  onOpenOnboarding: () => void,
): View {
  const retryOptions = Array.from({ length: MAX_RETRIES_LIMIT + 1 }, (_, n) =>
    `<option value="${n}">${n === 0 ? t("settings.retriesZero") : t("settings.retriesN", { n })}</option>`,
  ).join("");
  root.innerHTML = `
    <div class="sj-view">
      <div class="sj-view-head"><h2>${t("settings.title")}</h2></div>
      <div class="sj-view-body">
        <section class="sj-sec" aria-labelledby="se-map-title">
          <div class="sj-sec-head"><h3 id="se-map-title">${t("map.title")}</h3><span class="jk-hint">${t("map.sub")}</span></div>
          <div class="sj-map" id="se-map"><p class="jk-hint">${t("common.loading")}</p></div>
          <p class="jk-hint sj-map-legend"><span class="sj-key is-live"></span>${t("map.legendLive")} <span class="sj-key is-idle"></span>${t("map.legendIdle")} <span class="sj-key is-config"></span>${t("map.legendConfig")}</p>
        </section>

        <section class="sj-sec" aria-labelledby="se-app-title">
          <div class="sj-sec-head"><h3 id="se-app-title">${t("settings.app")}</h3></div>
          <div class="jk-settings sj-rows">
            <div class="jk-setting">
              <div><b>${t("settings.language")}</b><p id="se-lang-help">${t("settings.languageHelp")}</p></div>
              <select class="jk-select jk-select-s" id="se-lang" aria-label="${t("settings.language")}" aria-describedby="se-lang-help" disabled>
                <option value="system">${t("settings.langSystem")}</option>
                <option value="ko">${t("lang.ko")}</option>
                <option value="en">${t("lang.en")}</option>
              </select>
            </div>
            <div class="jk-setting">
              <div><b>${t("settings.login")}</b><p id="se-login-help">${t("settings.loginHelp")}</p></div>
              <label class="jk-switch"><input type="checkbox" role="switch" id="se-login" aria-describedby="se-login-help" disabled> <span id="se-login-label">${t("common.off")}</span></label>
            </div>
            <div class="jk-setting">
              <div><b>${t("settings.helper")}</b><p id="se-helper-help">${t("settings.helperHelp")}</p><p id="se-helper-state">${t("common.loading")}</p></div>
              <button type="button" class="jk-btn jk-btn-soft" id="se-helper-remove" aria-describedby="se-helper-help" disabled>${t("settings.helperRemove")}</button>
            </div>
            <div class="jk-setting">
              <div><b>${t("settings.notify")}</b><p>${t("settings.notifyHelp")}</p></div>
              <label class="jk-switch"><input type="checkbox" role="switch" id="se-notify" disabled> <span id="se-notify-label">${t("common.on")}</span></label>
            </div>
            <div class="jk-setting">
              <div><b>${t("settings.version")}</b><p>${t("settings.versionHelp")}</p></div>
              <span class="sj-mono" id="se-version">${t("common.loading")}</span>
            </div>
            <div class="jk-setting">
              <div><b>${t("settings.onboarding")}</b><p>${t("settings.onboardingHelp")}</p></div>
              <button type="button" class="jk-btn jk-btn-soft" id="se-onboarding">${t("settings.onboardingOpen")}</button>
            </div>
          </div>
        </section>

        <section class="sj-sec" aria-labelledby="se-auto-title">
          <div class="sj-sec-head"><h3 id="se-auto-title">${t("settings.autoTitle")}</h3><span class="jk-hint">${t("settings.autoSub")}</span></div>
          <div class="jk-settings sj-rows">
            <div class="jk-setting">
              <div><b>${t("settings.autoMode")}</b><p>${t("settings.autoModeHelp")}</p><p id="se-auto-pw">${t("settings.autoPasswordHelp")}</p></div>
              <select class="jk-select jk-select-s" id="se-auto-mode" aria-label="${t("settings.autoMode")}" aria-describedby="se-auto-pw" disabled>
                <option value="off">${t("settings.autoOff")}</option>
                <option value="launch">${t("settings.autoLaunch")}</option>
                <option value="network">${t("settings.autoNetwork")}</option>
              </select>
            </div>
            <div class="jk-setting">
              <div><b>${t("settings.autoProfile")}</b><p>${t("settings.autoProfileHelp")}</p></div>
              <select class="jk-select jk-select-s" id="se-auto-profile" aria-label="${t("settings.autoProfile")}" disabled></select>
            </div>
            <div class="jk-setting">
              <div><b>${t("settings.netCurrent")}</b><p id="se-net-line" class="sj-wrap-text"></p></div>
              <button type="button" class="jk-btn jk-btn-soft" id="se-net-add" disabled>${icon("plus")} ${t("settings.netAdd")}</button>
            </div>
            <div class="jk-setting sj-stack">
              <div><b>${t("settings.trusted")}</b><p>${t("settings.trustedHelp")}</p></div>
              <ul class="sj-trusted" id="se-trusted"></ul>
            </div>
          </div>
        </section>

        <section class="sj-sec" aria-labelledby="se-drop-title">
          <div class="sj-sec-head"><h3 id="se-drop-title">${t("settings.dropTitle")}</h3><span class="jk-hint">${t("settings.dropSub")}</span></div>
          <div class="jk-settings sj-rows">
            <div class="jk-setting">
              <div><b>${t("settings.retries")}</b><p>${t("settings.retriesHelp")}</p></div>
              <select class="jk-select jk-select-s" id="se-retries" aria-label="${t("settings.retries")}" disabled>${retryOptions}</select>
            </div>
            <div class="jk-setting">
              <div><b>${t("settings.exhausted")}</b><p id="se-exhausted-help"></p></div>
              <div class="jk-segment" role="group" aria-label="${t("settings.exhaustedAria")}" id="se-exhausted">
                <button type="button" value="release" aria-pressed="true" disabled>${t("settings.exhaustedRelease")}</button>
                <button type="button" value="block" aria-pressed="false" disabled>${t("settings.exhaustedBlock")}</button>
              </div>
            </div>
          </div>
        </section>
        <p id="se-result" role="status" class="jk-hint"></p>
      </div>
    </div>`;

  const map = root.querySelector<HTMLElement>("#se-map")!;
  const login = root.querySelector<HTMLInputElement>("#se-login")!;
  const loginLabel = root.querySelector<HTMLElement>("#se-login-label")!;
  const loginHelp = root.querySelector<HTMLElement>("#se-login-help")!;
  const language = root.querySelector<HTMLSelectElement>("#se-lang")!;
  const notify = root.querySelector<HTMLInputElement>("#se-notify")!;
  const notifyLabel = root.querySelector<HTMLElement>("#se-notify-label")!;
  const retries = root.querySelector<HTMLSelectElement>("#se-retries")!;
  const exhausted = root.querySelector<HTMLElement>("#se-exhausted")!;
  const exhaustedHelp = root.querySelector<HTMLElement>("#se-exhausted-help")!;
  const result = root.querySelector<HTMLElement>("#se-result")!;
  const autoMode = root.querySelector<HTMLSelectElement>("#se-auto-mode")!;
  const autoProfile = root.querySelector<HTMLSelectElement>("#se-auto-profile")!;
  const netLine = root.querySelector<HTMLElement>("#se-net-line")!;
  const netAdd = root.querySelector<HTMLButtonElement>("#se-net-add")!;
  const trustedList = root.querySelector<HTMLElement>("#se-trusted")!;
  const helperState = root.querySelector<HTMLElement>("#se-helper-state")!;
  const helperRemove = root.querySelector<HTMLButtonElement>("#se-helper-remove")!;

  let profiles: Profile[] = [];
  const hops = new Map<string, Hop[] | string>();
  let settings: AppSettings | null = null;
  let network: CurrentNetwork | null = null;
  let networkError = "";
  let networkLoading = false;
  let networkAt = 0;

  const showResult = (text: string, error = false) => {
    result.className = error ? "jk-error" : "jk-hint";
    result.innerHTML = error ? `${icon("info", "jk-i-s")} ${esc(text)}` : esc(text);
  };

  const renderSettings = () => {
    if (!settings) return;
    notify.checked = settings.notify;
    language.value = settings.language;
    notifyLabel.textContent = settings.notify ? t("common.on") : t("common.off");
    retries.value = String(settings.reconnect.max_retries);
    exhaustedHelp.textContent = exhaustedHelpText(settings.reconnect.on_exhausted);
    exhausted.querySelectorAll<HTMLButtonElement>("button").forEach((b) => {
      b.setAttribute("aria-pressed", String(b.value === settings!.reconnect.on_exhausted));
    });
    [language, notify, retries, ...exhausted.querySelectorAll("button")].forEach((el) => {
      (el as HTMLInputElement).disabled = false;
    });
    renderAuto();
  };

  const isTrusted = (n: CurrentNetwork) =>
    !!settings?.auto_connect.trusted.some((x) => x.gateway_ip === n.gateway_ip && x.gateway_mac === n.gateway_mac);

  let profileOptions = "";
  const renderAuto = () => {
    if (!settings) return;
    const auto = settings.auto_connect;
    autoMode.value = auto.mode;
    autoMode.disabled = false;
    const known = profiles.some((p) => p.id === auto.profile_id);
    const options =
      (known ? "" : `<option value="">${t("settings.autoProfilePick")}</option>`) +
      profiles.map((p) => `<option value="${esc(p.id)}">${esc(p.name)}</option>`).join("");
    // 네트워크 줄을 갱신할 때마다 목록을 다시 만들면 열려 있던 선택 상자가 닫히거나 값이 되돌아간다.
    if (options !== profileOptions) {
      profileOptions = options;
      autoProfile.innerHTML = options;
    }
    if (document.activeElement !== autoProfile) autoProfile.value = known ? (auto.profile_id ?? "") : "";
    // 자동 연결을 켜기 전에 프로필부터 고를 수 있어야 한다.
    autoProfile.disabled = profiles.length === 0;

    if (networkError) {
      netLine.className = "jk-error sj-wrap-text";
      netLine.innerHTML = `${icon("info", "jk-i-s")} ${esc(t("settings.netFailed", { error: networkError }))}`;
    } else if (!network) {
      netLine.className = "sj-wrap-text";
      netLine.textContent = t("settings.netNone");
    } else {
      netLine.className = "sj-wrap-text";
      const trust = isTrusted(network) ? t("settings.netTrusted") : t("settings.netUntrusted");
      netLine.textContent = `${t("settings.netLine", { ip: network.gateway_ip, mac: network.gateway_mac, iface: network.interface })} · ${trust}`;
    }
    netAdd.disabled = !network || isTrusted(network);

    trustedList.innerHTML = auto.trusted.length
      ? auto.trusted
          .map((n, i) => {
            const now = network && network.gateway_ip === n.gateway_ip && network.gateway_mac === n.gateway_mac;
            return `<li><span class="sj-mono sj-trusted-label" title="${esc(`${n.gateway_ip} ${n.gateway_mac}`)}">${esc(n.label)}</span>${
              now ? ` <span class="jk-tag jk-tag-green">${t("settings.trustedNow")}</span>` : ""
            }<button type="button" class="jk-btn jk-btn-icon" data-i="${i}" aria-label="${esc(t("settings.trustedDelete", { label: n.label }))}">${icon("close")}</button></li>`;
          })
          .join("")
      : `<li class="jk-hint">${t("settings.trustedEmpty")}</li>`;
  };

  const loadNetwork = async () => {
    if (networkLoading) return;
    networkLoading = true;
    try {
      network = await getCurrentNetwork();
      networkError = "";
    } catch (e) {
      network = null;
      networkError = errorText(e);
    } finally {
      networkLoading = false;
      networkAt = Date.now();
      renderAuto();
    }
  };

  const renderLogin = (status: LoginItemStatus) => {
    login.checked = status.enabled;
    login.disabled = !status.available && !status.enabled;
    loginLabel.textContent = status.enabled ? t("common.on") : t("common.off");
    loginHelp.textContent = status.available
      ? t("settings.loginHelp")
      : `${t("settings.loginHelp")} ${status.reason ?? ""}`;
  };

  let helper: HelperStatus | null = null;
  let helperSeq = 0;
  const syncHelperButton = () => {
    helperRemove.disabled = helperRemoval !== null || !helper?.removable;
  };
  const renderHelper = (status: HelperStatus) => {
    helper = status;
    helperState.className = "";
    helperState.textContent = status.message;
    syncHelperButton();
  };
  const showHelperError = (text: string) => {
    helperState.className = "jk-error";
    helperState.innerHTML = `${icon("info", "jk-i-s")} ${esc(text)}`;
  };
  const loadHelper = async () => {
    const seq = ++helperSeq;
    try {
      const status = await getHelperStatus();
      if (seq === helperSeq) renderHelper(status);
    } catch (e) {
      if (seq !== helperSeq) return;
      helper = null;
      showHelperError(t("settings.helperFailed", { error: errorText(e) }));
      syncHelperButton();
    }
  };
  const followRemoval = async (removal: Promise<HelperStatus>) => {
    syncHelperButton();
    try {
      const status = await removal;
      // 제거 전에 시작한 상태 읽기가 늦게 도착해 결과를 덮지 않게 한다.
      helperSeq++;
      renderHelper(status);
      showResult(t("settings.helperRemoved"));
    } catch (e) {
      showResult(errorText(e), true);
      await loadHelper();
      // 결과 문구는 화면 맨 아래에 있어 이 버튼을 누른 위치에서는 보이지 않는다.
      showHelperError(errorText(e));
    }
  };

  const save = async (next: AppSettings) => {
    const previous = settings;
    settings = next;
    renderSettings();
    try {
      await saveSettings(next);
      showResult(t("settings.saved"));
    } catch (e) {
      settings = previous;
      renderSettings();
      showResult(t("settings.saveFailed", { error: errorText(e) }), true);
    }
  };

  language.addEventListener("change", async () => {
    if (!settings) return;
    const previous = settings;
    const next = { ...settings, language: language.value as LanguageSetting };
    language.disabled = true;
    try {
      await saveSettings(next);
    } catch (e) {
      language.value = previous.language;
      language.disabled = false;
      showResult(t("settings.saveFailed", { error: errorText(e) }), true);
      return;
    }
    settings = next;
    try {
      await loadLang();
    } catch (e) {
      language.disabled = false;
      showResult(t("top.langError", { error: errorText(e) }), true);
      return;
    }
    onLanguageChange();
  });
  autoMode.addEventListener("change", () => {
    if (!settings) return;
    const mode = autoMode.value as AutoConnectMode;
    let profileId = settings.auto_connect.profile_id;
    if (mode !== "off" && !profiles.some((p) => p.id === profileId)) {
      profileId = profiles[0]?.id ?? null;
      if (profileId === null) {
        autoMode.value = settings.auto_connect.mode;
        showResult(t("settings.autoNeedProfile"), true);
        return;
      }
    }
    void save({ ...settings, auto_connect: { ...settings.auto_connect, mode, profile_id: profileId } });
  });
  autoProfile.addEventListener("change", () => {
    if (!settings || !autoProfile.value) return;
    void save({ ...settings, auto_connect: { ...settings.auto_connect, profile_id: autoProfile.value } });
  });
  netAdd.addEventListener("click", () => {
    if (!settings || !network || isTrusted(network)) return;
    const entry = {
      gateway_ip: network.gateway_ip,
      gateway_mac: network.gateway_mac,
      label: `${network.gateway_ip} (${network.gateway_mac.slice(0, 8)})`,
    };
    void save({ ...settings, auto_connect: { ...settings.auto_connect, trusted: [...settings.auto_connect.trusted, entry] } });
  });
  trustedList.addEventListener("click", (event) => {
    const button = (event.target as HTMLElement).closest<HTMLButtonElement>("button[data-i]");
    if (!button || !settings) return;
    const index = Number(button.dataset.i);
    const trusted = settings.auto_connect.trusted.filter((_, i) => i !== index);
    void save({ ...settings, auto_connect: { ...settings.auto_connect, trusted } });
  });
  notify.addEventListener("change", () => {
    if (settings) void save({ ...settings, notify: notify.checked });
  });
  retries.addEventListener("change", () => {
    if (settings)
      void save({ ...settings, reconnect: { ...settings.reconnect, max_retries: Number(retries.value) } });
  });
  exhausted.addEventListener("click", (event) => {
    const button = (event.target as HTMLElement).closest<HTMLButtonElement>("button[value]");
    if (!button || !settings || button.value === settings.reconnect.on_exhausted) return;
    void save({ ...settings, reconnect: { ...settings.reconnect, on_exhausted: button.value as OnExhausted } });
  });
  login.addEventListener("change", async () => {
    const wanted = login.checked;
    login.disabled = true;
    try {
      renderLogin(await setLoginItem(wanted));
      showResult(wanted ? t("settings.loginOn") : t("settings.loginOff"));
    } catch (e) {
      login.checked = !wanted;
      login.disabled = false;
      showResult(errorText(e), true);
    }
  });

  helperRemove.addEventListener("click", () => {
    const removal = uninstallHelper().finally(() => {
      helperRemoval = null;
    });
    helperRemoval = removal;
    void followRemoval(removal);
  });

  const drawMap = () => {
    map.innerHTML = renderMap(profiles, hops, getStatus(), map.clientWidth - 2 * MAP_PAD);
  };

  const loadMap = async () => {
    try {
      profiles = await listProfiles();
    } catch (e) {
      map.innerHTML = `<p class="jk-error">${icon("info", "jk-i-s")} ${esc(t("map.profilesFailed", { error: errorText(e) }))}</p>`;
      return;
    }
    renderAuto();
    // 프로필에 경유 호스트를 적지 않았으면 ssh가 설정 파일의 ProxyJump를 쓰므로 그 값을 보여 준다.
    await Promise.all(
      profiles.map(async (p) => {
        if (p.ssh.jump.length) {
          hops.set(p.id, p.ssh.jump.map((label) => ({ label, fromConfig: false })));
          return;
        }
        try {
          const d = await resolveSshHost(p.ssh.host, p.ssh.config_file ?? null);
          hops.set(p.id, d.jump.map((label) => ({ label, fromConfig: true })));
        } catch (e) {
          hops.set(p.id, t("map.hopFailed", { error: errorText(e) }));
        }
      }),
    );
    drawMap();
  };

  void loadMap();
  void loadNetwork();
  void loadHelper();
  if (helperRemoval) void followRemoval(helperRemoval);
  root.querySelector<HTMLButtonElement>("#se-onboarding")!.addEventListener("click", onOpenOnboarding);
  void getAppVersion()
    .then((v) => {
      root.querySelector<HTMLElement>("#se-version")!.textContent = v;
    })
    .catch(() => {
      root.querySelector<HTMLElement>("#se-version")!.textContent = t("common.none");
    });

  void getSettings()
    .then((s) => {
      settings = s;
      renderSettings();
    })
    .catch((e) => showResult(t("settings.loadFailed", { error: errorText(e) }), true));
  void getLoginItem()
    .then(renderLogin)
    .catch((e) => showResult(t("settings.loginFailed", { error: errorText(e) }), true));

  const statusKey = (s: Status | null) => `${s?.state}|${s?.profile_id}`;
  let lastKey = "";
  // 상태를 읽을 때마다 launchctl을 실행하므로 연결 상태가 바뀔 때만 다시 읽는다.
  let helperKey = statusKey(getStatus());
  return {
    update: () => {
      // 프로세스를 띄워 읽으므로 상태 폴링마다 부르지 않고 몇 초에 한 번만 읽는다.
      if (Date.now() - networkAt > NETWORK_REFRESH_MS) void loadNetwork();
      const key = statusKey(getStatus());
      if (key !== helperKey) {
        helperKey = key;
        void loadHelper();
      }
      if (key !== lastKey && profiles.length) {
        lastKey = key;
        drawMap();
      }
    },
  };
}
