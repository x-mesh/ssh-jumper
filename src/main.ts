import {
  errorText,
  getLogs,
  getStatus,
  getTraffic,
  type LogEntry,
  setOnboardingDone,
  shouldOnboard,
  type Status,
  type Traffic,
} from "./api";
import { listen } from "@tauri-apps/api/event";
import { esc, icon, latencyLabel, stateLabel, STATE_TAG } from "./format";
import { loadLang, t, useNavigatorLang } from "./i18n";
import { mountLogs } from "./views/logs";
import { mountOnboarding } from "./views/onboarding";
import { mountProfiles } from "./views/profiles";
import { mountSettings } from "./views/settings";
import { mountStatus, type View } from "./views/status";
import { mountTraffic } from "./views/traffic";
import "./styles.css";

const app = document.querySelector<HTMLDivElement>("#app");
if (!app) {
  throw new Error("#app element not found");
}

const POLL_MS = 1000;
const MAX_LOGS = 1000;

const dark = window.matchMedia("(prefers-color-scheme: dark)");
const applyScheme = () => {
  document.documentElement.dataset.jkScheme = dark.matches ? "dark" : "light";
};
applyScheme();
dark.addEventListener("change", applyScheme);

let status: Status | null = null;
let traffic: Traffic[] = [];
let logs: LogEntry[] = [];
let pollError = "";
let langError = "";

const ROUTES = [
  { id: "status", icon: "pulse" },
  { id: "profiles", icon: "layers" },
  { id: "traffic", icon: "bar-chart" },
  { id: "logs", icon: "list" },
  { id: "settings", icon: "gear" },
] as const;
type RouteId = (typeof ROUTES)[number]["id"];

let viewRoot!: HTMLElement;
let topState!: HTMLElement;
let topError!: HTMLElement;

function buildShell(): void {
  app!.innerHTML = `
  <div class="jk-shell">
    <nav class="jk-shell-nav" aria-label="${t("nav.main")}">
      <div class="jk-shell-brand"><i aria-hidden="true"></i> ssh-jumper</div>
      <ul>
        ${ROUTES.map((r) => `<li><a href="#${r.id}" data-route="${r.id}">${icon(r.icon)} ${t(`nav.${r.id}`)}</a></li>`).join("")}
      </ul>
    </nav>
    <div class="jk-shell-top"><span id="top-state"></span><span id="top-error" class="jk-error" role="alert" hidden></span></div>
    <main class="jk-shell-main" id="view"></main>
  </div>`;
  viewRoot = app!.querySelector<HTMLElement>("#view")!;
  topState = app!.querySelector<HTMLElement>("#top-state")!;
  topError = app!.querySelector<HTMLElement>("#top-error")!;
}

let current: View | null = null;
let currentId: RouteId | null = null;

/** 다른 화면으로 넘기는 일회성 요청. hash에 두면 뒤로 가기나 언어 변경으로 다시 마운트될 때 되풀이된다. */
type Intent = { kind: "newProfile"; host: string } | { kind: "connect"; profileId: string };
let pendingIntent: Intent | null = null;

function navigate(id: RouteId, intent: Intent): void {
  pendingIntent = intent;
  if (location.hash === `#${id}`) {
    show(id, true);
    render();
  } else {
    location.hash = `#${id}`;
  }
}

const routeFromHash = (): RouteId =>
  ROUTES.find((r) => `#${r.id}` === location.hash)?.id ?? "status";

function show(id: RouteId, force = false): void {
  if (id === currentId && !force) return;
  currentId = id;
  app!.querySelectorAll<HTMLElement>("[data-route]").forEach((a) => {
    if (a.dataset.route === id) a.setAttribute("aria-current", "page");
    else a.removeAttribute("aria-current");
  });
  viewRoot.innerHTML = "";
  const intent = pendingIntent;
  pendingIntent = null;
  switch (id) {
    case "status":
      current = mountStatus(viewRoot, () => status, {
        connectId: intent?.kind === "connect" ? intent.profileId : undefined,
        onNewProfile: (host) => navigate("profiles", { kind: "newProfile", host }),
      });
      break;
    case "profiles":
      current = mountProfiles(viewRoot, () => status, () => void poll(), {
        newHost: intent?.kind === "newProfile" ? intent.host : undefined,
        onSaveAndConnect: (profileId) => navigate("status", { kind: "connect", profileId }),
      });
      break;
    case "traffic":
      current = mountTraffic(viewRoot, () => traffic, () => void poll());
      break;
    case "logs":
      current = mountLogs(viewRoot, () => logs);
      break;
    case "settings":
      current = mountSettings(viewRoot, () => status, rebuildForLanguage, showOnboarding);
      break;
  }
}

/**
 * 온보딩은 셸 밖에서 창 전체를 쓴다. 끝내거나 건너뛰면 다시 띄우지 않게 기록하고 셸로 돌아간다.
 * 기록에 실패해도 사용자를 붙잡지 않는다. 다음 실행에 온보딩이 한 번 더 나올 뿐이다.
 */
function showOnboarding(): void {
  current = null;
  currentId = null;
  topState = undefined!;
  app!.innerHTML = `<div class="sj-ob-page"></div>`;
  const finish = (route: RouteId, intent: Intent | null) => {
    void setOnboardingDone(true).catch(() => {});
    pendingIntent = intent;
    buildShell();
    // hash를 바꿔도 hashchange가 나지 않게 해서 화면을 한 번만 마운트한다(일회성 요청이 거기서 쓰인다).
    history.replaceState(null, "", `#${route}`);
    show(route, true);
    render();
    void poll();
  };
  mountOnboarding(app!.querySelector<HTMLElement>(".sj-ob-page")!, {
    onSaved: (profileId, connectNow) => finish("status", connectNow ? { kind: "connect", profileId } : null),
    onSkip: () => finish("status", null),
    onAdvanced: () => finish("profiles", { kind: "newProfile", host: "" }),
  });
}

function topLatency(s: Status): string {
  const label = latencyLabel(s);
  return label ? ` · ${esc(label)}` : "";
}

function render(): void {
  // 언어를 읽는 동안 가시성 변화로 폴링이 먼저 시작될 수 있다. 셸은 start()가 만든 뒤에 그린다.
  if (!topState) return;
  topState.innerHTML = status
    ? `<span class="jk-tag ${STATE_TAG[status.state]}">${stateLabel(status.state)}${topLatency(status)}</span>${
        status.state === "connected" && status.cidrs.length
          ? ` <span class="jk-hint">${t("top.cidrsOn", { on: status.cidrs.filter((c) => c.enabled).length, total: status.cidrs.length })}</span>`
          : ""
      }${status.pf_warning ? ` <span class="jk-tag jk-tag-red" title="${esc(status.pf_warning)}">${t("top.pfConflict")}</span>` : ""}`
    : "";
  const errorLine = pollError || langError;
  topError.hidden = errorLine === "";
  topError.innerHTML = errorLine ? `${icon("info", "jk-i-s")} ${esc(errorLine)}` : "";
  current?.update();
}

let polling = false;
async function poll(): Promise<void> {
  if (polling) return;
  polling = true;
  try {
    const lastSeq = logs.length ? logs[logs.length - 1].seq : 0;
    const [s, t, l] = await Promise.all([getStatus(), getTraffic(), getLogs(lastSeq)]);
    status = s;
    traffic = t;
    if (l.length) logs = [...logs, ...l].slice(-MAX_LOGS);
    pollError = "";
  } catch (e) {
    pollError = t("top.pollError", { error: errorText(e) });
  } finally {
    polling = false;
  }
  render();
}

let timer: number | undefined;
function startPolling(): void {
  if (timer !== undefined) return;
  void poll();
  timer = window.setInterval(() => void poll(), POLL_MS);
}
function stopPolling(): void {
  if (timer === undefined) return;
  window.clearInterval(timer);
  timer = undefined;
}
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible") startPolling();
  else stopPolling();
});

window.addEventListener("hashchange", () => {
  if (!topState) return;
  show(routeFromHash());
  render();
});

/** 언어가 바뀌면 셸을 다시 그리고 현재 화면을 새로 마운트한다. 오류 문구도 새 언어로 만든다. */
function rebuildForLanguage(): void {
  langError = "";
  pollError = "";
  buildShell();
  show(routeFromHash(), true);
  render();
  void poll();
}

async function start(): Promise<void> {
  try {
    await loadLang();
  } catch (e) {
    useNavigatorLang();
    langError = t("top.langError", { error: errorText(e) });
  }
  // 읽지 못하면 온보딩 없이 평소 화면을 연다. 기존 사용자를 온보딩에 가두지 않는다.
  const onboard = await shouldOnboard().catch(() => false);
  if (onboard) showOnboarding();
  else {
    buildShell();
    show(routeFromHash());
    render();
  }
  if (document.visibilityState === "visible") startPolling();
}
// 메뉴 막대의 "프로필 만들기…". 온보딩 중이면 온보딩이 이미 프로필을 만드는 화면이라 그대로 둔다.
void listen("tray:new-profile", () => {
  if (!topState) return;
  navigate("profiles", { kind: "newProfile", host: "" });
});

void start();
