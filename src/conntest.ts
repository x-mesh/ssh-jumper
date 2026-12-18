import type { Draft } from "./draft";
import { esc, icon } from "./format";
import { t } from "./i18n";

export type ConnTest =
  | { kind: "idle" }
  | { kind: "running"; host: string }
  | { kind: "ok"; host: string }
  | { kind: "error"; text: string };

/** 연결 테스트 결과가 유효한지 가르는 접속 설정. 이름이나 대역이 바뀌어도 결과는 그대로다. */
export function sshSettings(d: Draft): string {
  return JSON.stringify([d.host.trim(), d.user, d.port, d.identity, d.configFile, d.jump]);
}

export function connTestHtml(state: ConnTest): string {
  switch (state.kind) {
    case "idle":
      return "";
    case "running":
      return `<p class="jk-hint">${esc(t("conn.running", { host: state.host }))}</p>`;
    case "ok":
      return `<p class="sj-conn-ok">${icon("check-circle", "jk-i-s")} ${esc(t("conn.ok", { host: state.host }))}</p>`;
    case "error":
      return `<p class="jk-error">${icon("alert", "jk-i-s")} ${esc(state.text)}</p>`;
  }
}
