import { errorText, resetTraffic, type Traffic } from "../api";
import { esc, formatBytes, icon } from "../format";
import { t } from "../i18n";
import type { View } from "./status";

export function mountTraffic(root: HTMLElement, getTraffic: () => Traffic[], refresh: () => void): View {
  root.innerHTML = `
    <div class="sj-view">
      <div class="sj-view-head">
        <h2>${t("traffic.title")}</h2>
        <p class="jk-error" id="tr-error" role="alert" hidden></p>
        <button type="button" class="jk-btn" id="tr-reset" style="margin-left:auto">${icon("refresh")} ${t("traffic.reset")}</button>
      </div>
      <div></div>
      <div class="sj-view-body">
      <div class="jk-grid-wrap" tabindex="0" role="region" aria-label="${t("traffic.region")}">
        <table class="jk-grid">
          <thead><tr><th scope="col">${t("traffic.colTarget")}</th><th scope="col" class="jk-num">${t("traffic.colOut")}</th><th scope="col" class="jk-num">${t("traffic.colIn")}</th><th scope="col" class="jk-num">${t("traffic.colActive")}</th><th scope="col" class="jk-num">${t("traffic.colTotal")}</th></tr></thead>
          <tbody id="tr-body"></tbody>
        </table>
      </div>
      </div>
    </div>`;
  const body = root.querySelector<HTMLElement>("#tr-body")!;
  const resetButton = root.querySelector<HTMLButtonElement>("#tr-reset")!;
  const resetError = root.querySelector<HTMLElement>("#tr-error")!;

  resetButton.addEventListener("click", async () => {
    resetButton.disabled = true;
    try {
      await resetTraffic();
      resetError.hidden = true;
      refresh();
    } catch (e) {
      resetError.hidden = false;
      resetError.innerHTML = `${icon("info", "jk-i-s")} ${esc(t("traffic.resetFailed", { error: errorText(e) }))}`;
    } finally {
      resetButton.disabled = false;
    }
  });

  const update = () => {
    const rows = getTraffic();
    const nums = (r: { bytes_out: number; bytes_in: number; active: number; total: number }) =>
      `<td class="jk-num">${formatBytes(r.bytes_out)}</td><td class="jk-num">${formatBytes(r.bytes_in)}</td><td class="jk-num">${r.active}</td><td class="jk-num">${r.total}</td>`;
    body.innerHTML = rows.length
      ? rows
          .map((row) => {
            const cidrRow = `<tr><th scope="row" class="sj-th-row">${esc(row.cidr)}</th>${nums(row)}</tr>`;
            const hostRows = row.hosts
              .map((h) => {
                const name = h.name ? ` <span class="sj-host-name" title="${esc(h.name)}">· ${esc(h.name)}</span>` : "";
                return `<tr><td class="sj-indent">${esc(h.ip)}${name}</td>${nums(h)}</tr>`;
              })
              .join("");
            const untracked = row.untracked
              ? `<tr><td colspan="5" class="sj-indent jk-hint">${esc(t("traffic.untracked", { n: row.untracked }))}</td></tr>`
              : "";
            return cidrRow + hostRows + untracked;
          })
          .join("")
      : `<tr><td colspan="5"><span class="jk-empty-cell">${t("traffic.empty")}</span></td></tr>`;
  };
  update();
  return { update };
}
