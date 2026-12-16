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
}

export interface HostTraffic {
  ip: string;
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

export interface AppSettings {
  reconnect: { max_retries: number; on_exhausted: OnExhausted };
  notify: boolean;
  language: LanguageSetting;
}

export interface LoginItemStatus {
  enabled: boolean;
  available: boolean;
  reason: string | null;
}

export const MAX_RETRIES_LIMIT = 10;
export const getSettings = () => invoke<AppSettings>("get_settings");
export const saveSettings = (settings: AppSettings) => invoke<void>("save_settings", { settings });
export const getLanguage = () => invoke<"ko" | "en">("get_language");
export const getLoginItem = () => invoke<LoginItemStatus>("get_login_item");
export const setLoginItem = (enabled: boolean) => invoke<LoginItemStatus>("set_login_item", { enabled });
export const getLogs = (sinceSeq: number) => invoke<LogEntry[]>("get_logs", { sinceSeq });
