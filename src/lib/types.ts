export type OsKind = "linux" | "windows";
export type NetworkMode = "offline" | "internet_only" | "lan_approved";
export type SessionStatus = "running" | "paused" | "stopped";
export type BaseStatus = "missing" | "preparing" | "ready" | "failed";

export interface Session {
  id: string;
  name: string;
  os: OsKind;
  base_image: string;
  ram_mb: number;
  vcpu: number;
  network_mode: NetworkMode;
  link_up: boolean;
  lan_approved: boolean;
  disk_path: string;
  qmp_port: number;
  status: SessionStatus;
  created_at: string;
  last_opened_at: string | null;
  disk_size_bytes: number;
  pid: number | null;
  injected_iso: string | null;
  vnc_ws_port: number;
  vnc_password: string | null;
}

export interface Settings {
  default_ram_mb: number;
  default_vcpu: number;
  default_network_mode: NetworkMode;
  host_reserve_mb: number;
  shutdown_on_exit: boolean;
  qemu_dir: string;
  display: string;
  storage_dir: string;
  autostart: boolean;
  tray: boolean;
  setup_done: boolean;
  cpu_model: string;
  guest_user: string;
  guest_password: string;
  windows_locale: string;
  windows_input_locale: string;
  windows_timezone: string;
}

export interface BaseImage {
  id: string;
  os: OsKind;
  label: string;
  file: string;
  status: BaseStatus;
  size_bytes: number;
  prepared_at: string | null;
  message: string;
  expires_at: string | null;
  sessions_count: number;
}

export interface HostInfo {
  os: string;
  qemu_path: string | null;
  qemu_version: string | null;
  qemu_img_path: string | null;
  qemu_img_version: string | null;
  qemu_bundled: boolean;
  accel: string;
  accel_detail: string;
  total_ram_mb: number;
  cpu_threads: number;
  data_dir: string;
  free_disk_bytes: number | null;
  checked: boolean;
}

export interface RamBudget {
  total_mb: number;
  reserve_mb: number;
  allocated_mb: number;
  available_mb: number;
}

export interface QmpLogEntry {
  at: string;
  session: string;
  command: string;
  result: string;
  ok: boolean;
}

export interface PrepProgress {
  base_id: string;
  stage: string;
  progress: number;
  message: string;
}

export interface CreateSessionRequest {
  name: string;
  base_image: string;
  ram_mb: number;
  vcpu: number;
  network_mode: NetworkMode;
  start_now: boolean;
  disk_dir: string | null;
}

export interface DriveInfo {
  mount: string;
  name: string;
  total_bytes: number;
  free_bytes: number;
  removable: boolean;
  system: boolean;
}

export interface ConsoleInfo {
  ws_port: number;
  password: string;
}

export interface WindowsSource {
  iso_path: string | null;
  iso_url: string | null;
  product_key: string | null;
}
