import { invoke } from "@tauri-apps/api/core";

export type ForwardKind = "local" | "remote" | "dynamic";

export interface SshConfig {
  host: string;
  user: string;
  port: number;
  identity_file: string | null;
  jump: string[];
  config_file?: string | null;
}

export interface CidrEntry {
  cidr: string;
  enabled: boolean;
}

export interface Forward {
  kind: ForwardKind;
  bind_addr: string;
  listen_port: number;
  dest_host: string | null;
  dest_port: number | null;
}

export interface Profile {
  id: string;
  name: string;
  ssh: SshConfig;
  cidrs: CidrEntry[];
  forwards: Forward[];
  /** 켜진 대역 안에서 터널로 보내지 않을 대역 */
  exclude?: string[];
  /** 이 도메인의 DNS 질의를 터널 너머의 서버에 묻는다 */
  dns?: { server: string; domains: string[] } | null;
}

export type ConnectionState =
  | "disconnected"
  | "connecting"
  | "connected"
  | "reconnecting"
  | "blocked"
  | "error";

export interface Status {
  state: ConnectionState;
  profile_id: string | null;
  message: string | null;
  reconnect_attempt: number;
  reconnect_max: number;
  cidrs: CidrEntry[];
  /** 연결된 동안 마지막으로 잰 터널 왕복 시간(ms). 재지 못했으면 null */
  latency_ms: number | null;
  /** ok: 측정값 있음, timeout: 응답 없음, unavailable: 서버가 측정을 거부해 안 잼, pending: 아직 */
  latency_state: "pending" | "ok" | "timeout" | "unavailable";
  /** 다른 프로그램이 pf를 바꿔 대역 트래픽이 터널로 가지 않을 때의 사유와 해결 방법. 없으면 null */
  pf_warning: string | null;
}

export interface HostTraffic {
  ip: string;
  /** DNS 릴레이를 거쳐 알게 된 이름. 모르면 null */
  name: string | null;
  bytes_out: number;
  bytes_in: number;
  active: number;
  total: number;
}

export interface Traffic {
  cidr: string;
  bytes_out: number;
  bytes_in: number;
  active: number;
  total: number;
  /** 송수신 바이트 합의 내림차순 */
  hosts: HostTraffic[];
  /** IP 상한을 넘어 IP별로 세지 못한 연결 수 */
  untracked: number;
}

export type LogLevel = "debug" | "info" | "warn" | "error";

export interface LogEntry {
  seq: number;
  ts_ms: number;
  level: LogLevel;
  source: string;
  message: string;
}

export function errorText(error: unknown): string {
  return typeof error === "string" ? error : error instanceof Error ? error.message : String(error);
}

export const listProfiles = () => invoke<Profile[]>("list_profiles");
export const saveProfile = (profile: Profile) => invoke<void>("save_profile", { profile });
export const deleteProfile = (id: string) => invoke<void>("delete_profile", { id });
export const listSshHosts = (configFile: string | null) =>
  invoke<string[]>("list_ssh_hosts", { configFile });

export interface HostDefaults {
  user: string;
  port: number;
  identity_file: string | null;
  jump: string[];
}

export interface RouteCandidate {
  cidr: string;
  dev: string | null;
  via: string | null;
}

export const suggestRoutes = (ssh: SshConfig) => invoke<RouteCandidate[]>("suggest_routes", { ssh });
export const testConnection = (ssh: SshConfig) => invoke<null>("test_connection", { ssh });
export const listIdentityFiles = () => invoke<string[]>("list_identity_files");
export const resolveSshHost = (alias: string, configFile: string | null) =>
  invoke<HostDefaults>("resolve_ssh_host", { alias, configFile });
export const connect = (profileId: string) => invoke<void>("connect", { profileId });
export const disconnect = () => invoke<void>("disconnect");
export const setCidrEnabled = (profileId: string, cidr: string, enabled: boolean) =>
  invoke<void>("set_cidr_enabled", { profileId, cidr, enabled });
export const setAllEnabled = (profileId: string, enabled: boolean) =>
  invoke<void>("set_all_enabled", { profileId, enabled });
export const getStatus = () => invoke<Status>("get_status");
export const getTraffic = () => invoke<Traffic[]>("get_traffic");
export const resetTraffic = () => invoke<void>("reset_traffic");
export type OnExhausted = "release" | "block";

export type LanguageSetting = "system" | "ko" | "en";

export type AutoConnectMode = "off" | "launch" | "network";

export interface TrustedNetwork {
  gateway_ip: string;
  /** 소문자 두 자리 16진수를 ':'로 이은 형식 */
  gateway_mac: string;
  label: string;
}

export interface AutoConnect {
  mode: AutoConnectMode;
  profile_id: string | null;
  trusted: TrustedNetwork[];
}

export interface AppSettings {
  reconnect: { max_retries: number; on_exhausted: OnExhausted };
  notify: boolean;
  language: LanguageSetting;
  auto_connect: AutoConnect;
  onboarding_done: boolean;
}

export interface CurrentNetwork {
  gateway_ip: string;
  gateway_mac: string;
  interface: string;
}

export interface LoginItemStatus {
  enabled: boolean;
  available: boolean;
  reason: string | null;
}

export type HelperState = "not_installed" | "ready" | "outdated" | "other_user" | "broken" | "not_loaded";

export interface HelperStatus {
  state: HelperState;
  message: string;
  removable: boolean;
}

export const getHelperStatus = () => invoke<HelperStatus>("get_helper_status");
export const uninstallHelper = () => invoke<HelperStatus>("uninstall_helper");

export const MAX_RETRIES_LIMIT = 10;
export const getSettings = () => invoke<AppSettings>("get_settings");
export const shouldOnboard = () => invoke<boolean>("should_onboard");
export const getAppVersion = () => invoke<string>("app_version");
export const setOnboardingDone = (done: boolean) => invoke<void>("set_onboarding_done", { done });
export const saveSettings = (settings: AppSettings) => invoke<void>("save_settings", { settings });
/** 기본 경로가 없거나 게이트웨이 MAC을 아직 모르면 null */
export const getCurrentNetwork = () => invoke<CurrentNetwork | null>("get_current_network");
export const getLanguage = () => invoke<"ko" | "en">("get_language");
export const getLoginItem = () => invoke<LoginItemStatus>("get_login_item");
export const setLoginItem = (enabled: boolean) => invoke<LoginItemStatus>("set_login_item", { enabled });
export const getLogs = (sinceSeq: number) => invoke<LogEntry[]>("get_logs", { sinceSeq });
