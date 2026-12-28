import type { ForwardKind, HostDefaults, Profile } from "./api";

export interface DraftForward {
  kind: ForwardKind;
  bind: string;
  listen: string;
  destHost: string;
  destPort: string;
}

export interface Draft {
  id: string;
  name: string;
  host: string;
  user: string;
  port: string;
  identity: string;
  configFile: string;
  jump: string[];
  cidrs: { cidr: string; enabled: boolean }[];
  exclude: string[];
  dnsServer: string;
  dnsDomains: string[];
  forwards: DraftForward[];
}

export function toDraft(p: Profile): Draft {
  return {
    id: p.id,
    name: p.name,
    host: p.ssh.host,
    user: p.ssh.user,
    port: String(p.ssh.port),
    identity: p.ssh.identity_file ?? "",
    configFile: p.ssh.config_file ?? DEFAULT_SSH_CONFIG,
    jump: [...p.ssh.jump],
    cidrs: p.cidrs.map((c) => ({ ...c })),
    exclude: [...(p.exclude ?? [])],
    dnsServer: p.dns?.server ?? "",
    dnsDomains: [...(p.dns?.domains ?? [])],
    forwards: p.forwards.map((f) => ({
      kind: f.kind,
      bind: f.bind_addr,
      listen: String(f.listen_port),
      destHost: f.dest_host ?? "",
      destPort: f.dest_port === null ? "" : String(f.dest_port),
    })),
  };
}

const DEFAULT_SSH_CONFIG = "~/.ssh/config";

/** 기본 경로는 null로 보낸다. 백엔드가 이때 ssh에 -F를 붙이지 않는다. */
export function configArg(value: string): string | null {
  const v = value.trim();
  return v === "" || v === DEFAULT_SSH_CONFIG ? null : v;
}

export function newDraft(): Draft {
  return {
    id: crypto.randomUUID(),
    name: "",
    host: "",
    user: "",
    port: "22",
    identity: "",
    configFile: DEFAULT_SSH_CONFIG,
    jump: [],
    cidrs: [],
    exclude: [],
    dnsServer: "",
    dnsDomains: [],
    forwards: [],
  };
}

export function parsePort(text: string): number | null {
  return text.trim() === "" ? null : Number(text.trim());
}

export function toProfile(d: Draft): Profile {
  const domains = d.dnsDomains.map((x) => x.trim()).filter((x) => x !== "");
  return {
    id: d.id,
    name: d.name.trim(),
    ssh: {
      host: d.host.trim(),
      user: d.user.trim(),
      port: parsePort(d.port) ?? 0,
      identity_file: d.identity.trim() === "" ? null : d.identity.trim(),
      config_file: configArg(d.configFile),
      jump: d.jump.map((j) => j.trim()).filter((j) => j !== ""),
    },
    cidrs: d.cidrs.map((c) => ({ cidr: c.cidr.trim(), enabled: c.enabled })),
    exclude: d.exclude.map((c) => c.trim()).filter((c) => c !== ""),
    dns: domains.length ? { server: d.dnsServer.trim(), domains } : null,
    forwards: d.forwards.map((f) => ({
      kind: f.kind,
      bind_addr: f.bind.trim(),
      listen_port: parsePort(f.listen) ?? 0,
      dest_host: f.kind === "dynamic" ? null : f.destHost.trim(),
      dest_port: f.kind === "dynamic" ? null : parsePort(f.destPort),
    })),
  };
}

/** 별칭을 고르면 그 설정으로 덮어쓰고, 별칭이 없을 때의 ssh 기본값은 비어 있는 칸에만 넣는다. */
export function applyHostDefaults(d: Draft, h: HostDefaults, overwrite: boolean): void {
  if (overwrite || d.user === "") d.user = h.user;
  if (overwrite || d.port === "" || d.port === "22") d.port = String(h.port);
  if (overwrite || d.identity === "") d.identity = h.identity_file ?? "";
  if (overwrite || d.jump.length === 0) d.jump = [...h.jump];
}

/** 대역이나 DNS를 쓰면 root 헬퍼가 필요하다. 헬퍼를 설치하거나 교체해야 할 때 연결이 관리자 암호를 묻는다. */
export function needsAdmin(d: Draft): boolean {
  return d.cidrs.some((c) => c.enabled) || d.dnsDomains.some((x) => x.trim() !== "");
}

export function carriesNothing(d: Draft): boolean {
  return d.forwards.length === 0 && !d.cidrs.some((c) => c.enabled);
}
