import type { LogEntry } from "../api";
import { esc, formatTime, levelLabel, LEVEL_TAG } from "../format";
import { t } from "../i18n";
import type { View } from "./status";

export function mountLogs(root: HTMLElement, getLogs: () => LogEntry[]): View {
  root.innerHTML = `
    <div class="sj-view">
      <div class="sj-view-head"><h2>${t("logs.title")}</h2></div>
      <div></div>
      <div class="sj-view-body" style="grid-template-rows:minmax(0,1fr);align-content:stretch">
      <div class="jk-grid-wrap" tabindex="0" role="region" aria-label="${t("logs.region")}" id="lg-wrap" style="max-height:100%;overflow:auto">
        <table class="jk-grid sj-sticky">
          <thead><tr><th scope="col">${t("logs.colTime")}</th><th scope="col">${t("logs.colLevel")}</th><th scope="col">${t("logs.colSource")}</th><th scope="col">${t("logs.colMessage")}</th></tr></thead>
          <tbody id="lg-body"></tbody>
        </table>
      </div>
      </div>
    </div>`;
  const wrap = root.querySelector<HTMLElement>("#lg-wrap")!;
  const body = root.querySelector<HTMLElement>("#lg-body")!;
  let shown = -1;

  const update = () => {
    const entries = getLogs();
    if (entries.length === shown) return;
    const atBottom = wrap.scrollHeight - wrap.scrollTop - wrap.clientHeight < 24;
    body.innerHTML = entries.length
      ? entries
          .map(
            (e) =>
              `<tr><td class="jk-num">${formatTime(e.ts_ms)}</td><td><span class="jk-tag ${LEVEL_TAG[e.level]}">${levelLabel(e.level)}</span></td><td>${esc(e.source)}</td><td class="sj-wrap">${esc(e.message)}</td></tr>`,
          )
          .join("")
      : `<tr><td colspan="4"><span class="jk-empty-cell">${t("logs.empty")}</span></td></tr>`;
    shown = entries.length;
    if (atBottom) wrap.scrollTop = wrap.scrollHeight;
  };
  update();
  return { update };
}
