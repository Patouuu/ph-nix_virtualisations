import { invoke } from "@tauri-apps/api/core";
import type {
  BaseImage,
  ConsoleInfo,
  DriveInfo,
  CreateSessionRequest,
  HostInfo,
  NetworkMode,
  QmpLogEntry,
  RamBudget,
  Session,
  Settings,
  WindowsSource,
} from "./types";

export const api = {
  hostInfo: () => invoke<HostInfo>("get_host_info"),
  refreshHost: () => invoke<HostInfo>("refresh_host"),
  settings: () => invoke<Settings>("get_settings"),
  saveSettings: (settings: Settings) => invoke<Settings>("save_settings", { settings }),
  ramBudget: (exclude?: string) => invoke<RamBudget>("get_ram_budget", { exclude: exclude ?? null }),
  drives: () => invoke<DriveInfo[]>("list_drives"),
  freeSpace: (path: string) => invoke<number | null>("free_space", { path }),
  storageDir: () => invoke<string>("storage_dir"),
  installQemu: () => invoke<HostInfo>("install_qemu"),
  enableWhpx: () => invoke<string>("enable_whpx"),
  console: (id: string) => invoke<ConsoleInfo>("get_console", { id }),
  prepConsole: (baseId: string) => invoke<ConsoleInfo>("get_prep_console", { baseId }),
  detachConsole: (id: string) => invoke<void>("detach_console", { id }),

  sessions: () => invoke<Session[]>("list_sessions"),
  create: (req: CreateSessionRequest) => invoke<Session>("create_session", { req }),
  start: (id: string) => invoke<void>("start_session", { id }),
  reconnect: (id: string) => invoke<void>("reconnect_session", { id }),
  stop: (id: string, force: boolean) => invoke<void>("stop_session", { id, force }),
  pause: (id: string, paused: boolean) => invoke<void>("pause_session", { id, paused }),
  setInternet: (id: string, up: boolean) => invoke<void>("set_internet", { id, up }),
  cutAllInternet: () => invoke<number>("cut_all_internet"),
  updateConfig: (id: string, ram_mb: number, vcpu: number, network_mode: NetworkMode) =>
    invoke<void>("update_session_config", { id, req: { ram_mb, vcpu, network_mode } }),
  reset: (id: string) => invoke<void>("reset_session", { id }),
  remove: (id: string) => invoke<void>("delete_session", { id }),
  inject: (id: string, files: string[]) => invoke<string>("inject_files", { id, files }),
  eject: (id: string) => invoke<void>("eject_files", { id }),
  qmpLog: () => invoke<QmpLogEntry[]>("get_qmp_log"),

  bases: () => invoke<BaseImage[]>("list_base_images"),
  prepareLinux: (baseId: string) => invoke<void>("prepare_linux_base", { baseId }),
  prepareWindows: (baseId: string, source: WindowsSource) =>
    invoke<void>("prepare_windows_base", { baseId, source }),
  cancelPrep: (baseId: string) => invoke<void>("cancel_base_prep", { baseId }),
  deleteBase: (baseId: string) => invoke<void>("delete_base_image", { baseId }),
};

export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return JSON.stringify(e);
}
