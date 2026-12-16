import type { ConnectionState, LogLevel, Status } from "./api";
import { t } from "./i18n";

export function esc(text: string): string {
  return text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

export function icon(id: string, extra = ""): string {
  return `<svg class="jk-i ${extra}" aria-hidden="true"><use href="#i-${id}"/></svg>`;
}

const UNITS = ["B", "KB", "MB", "GB", "TB"];

export function formatBytes(bytes: number): string {
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < UNITS.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return unit === 0 ? `${value} B` : `${value.toFixed(1)} ${UNITS[unit]}`;
}

export function formatTime(tsMs: number): string {
  const d = new Date(tsMs);
  const p = (n: number, w = 2) => String(n).padStart(w, "0");
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}.${p(d.getMilliseconds(), 3)}`;
}

export const stateLabel = (state: ConnectionState): string => t(`state.${state}`);

/** 연결된 동안 보일 지연 문구. 보일 것이 없으면 null */
export function latencyLabel(status: Status): string | null {
  if (status.state !== "connected") return null;
  if (status.latency_state === "ok" && status.latency_ms !== null) return `${status.latency_ms}ms`;
  if (status.latency_state === "timeout") return t("latency.timeout");
  return null;
}

export const STATE_TAG: Record<ConnectionState, string> = {
  disconnected: "jk-tag-mute",
  connecting: "jk-tag-yellow",
  connected: "jk-tag-green",
  reconnecting: "jk-tag-yellow",
  blocked: "jk-tag-red",
  error: "jk-tag-red",
};

export const levelLabel = (level: LogLevel): string => t(`level.${level}`);

export const LEVEL_TAG: Record<LogLevel, string> = {
  debug: "jk-tag-mute",
  info: "jk-tag-blue",
  warn: "jk-tag-yellow",
  error: "jk-tag-red",
};

/** 입력한 대역 문자열을 [시작, 끝] 주소 범위로 바꾼다. 형식이 틀리면 오류 문구를 돌려준다. */
export function parseCidr(input: string): { start: number; end: number; key: string } | string {
  const text = input.trim();
  if (text === "") return t("cidr.empty");
  if (text.includes(":")) return t("cidr.ipv6");
  const [addr, prefixText, ...rest] = text.split("/");
  if (prefixText === undefined || rest.length > 0) return t("cidr.prefixMissing");
  const octets = addr.split(".");
  if (
    octets.length !== 4 ||
    !octets.every((o) => /^\d{1,3}$/.test(o) && Number(o) <= 255)
  ) {
    return t("cidr.badIpv4");
  }
  if (!/^\d{1,2}$/.test(prefixText) || Number(prefixText) > 32) {
    return t("cidr.prefixRange");
  }
  const prefix = Number(prefixText);
  const value = octets.reduce((acc, o) => acc * 256 + Number(o), 0);
  const size = 2 ** (32 - prefix);
  const start = Math.floor(value / size) * size;
  const end = start + size - 1;
  if (start >= 0x7f000000 && end <= 0x7fffffff) return t("cidr.loopback");
  return { start, end, key: `${start}/${prefix}` };
}

export interface CidrCheck {
  errors: (string | null)[];
  warnings: (string | null)[];
}

/** 행마다 오류(형식, 중복)와 겹침 경고를 계산한다. */
export function checkCidrs(inputs: string[]): CidrCheck {
  const parsed = inputs.map(parseCidr);
  const errors: (string | null)[] = parsed.map((p) => (typeof p === "string" ? p : null));
  const warnings: (string | null)[] = inputs.map(() => null);
  const seen = new Map<string, number>();
  parsed.forEach((p, i) => {
    if (typeof p === "string") return;
    if (seen.has(p.key)) errors[i] = t("cidr.duplicate");
    else seen.set(p.key, i);
  });
  parsed.forEach((a, i) => {
    if (typeof a === "string" || errors[i]) return;
    parsed.forEach((b, j) => {
      if (i === j || typeof b === "string" || errors[j]) return;
      if (a.start <= b.start && b.end <= a.end && !(a.start === b.start && a.end === b.end)) {
        warnings[j] = t("cidr.containedIn", { other: inputs[i].trim() });
        warnings[i] ??= t("cidr.contains", { other: inputs[j].trim() });
      }
    });
  });
  return { errors, warnings };
}

export function portError(value: number | null, required = true): string | null {
  if (value === null || Number.isNaN(value)) return required ? t("port.required") : null;
  if (!Number.isInteger(value) || value < 1 || value > 65535) return t("port.range");
  return null;
}

export const MAX_DNS_DOMAINS = 16;

/** 백엔드(dns::validate_domain)와 같은 규칙. 통과하면 null, 아니면 오류 문구. */
export function dnsDomainError(input: string): string | null {
  const name = input.trim().toLowerCase();
  if (name === "" || name.length > 253) return t("dns.domainFormat");
  const labels = name.split(".");
  if (!labels.every((l) => /^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/.test(l))) return t("dns.domainFormat");
  if (name === "local" || name.endsWith(".local")) return t("dns.domainLocal");
  return null;
}

/** IPv4 또는 IPv4:포트. 백엔드(dns::parse_server)와 같은 규칙. */
export function dnsServerError(input: string): string | null {
  const m = /^([0-9.]+)(?::(\d{1,5}))?$/.exec(input.trim());
  const octets = m?.[1].split(".") ?? [];
  const ok = octets.length === 4 && octets.every((o) => /^(0|[1-9]\d{0,2})$/.test(o) && Number(o) <= 255);
  if (!m || !ok) return t("dns.serverFormat");
  if (m[2] !== undefined && (Number(m[2]) < 1 || Number(m[2]) > 65535)) return t("dns.serverFormat");
  return null;
}
