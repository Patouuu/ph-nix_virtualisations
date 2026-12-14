//! Types de données partagés entre le backend et le frontend (sérialisés en JSON).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OsKind {
    Linux,
    Windows,
}

/// Mode réseau d'une session.
/// - `Offline` : aucune carte réseau.
/// - `InternetOnly` : pile réseau filtrante de Phénix (Internet oui, LAN/hôte non).
/// - `LanApproved` : NAT QEMU standard (slirp), approuvé explicitement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkMode {
    Offline,
    InternetOnly,
    LanApproved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionStatus {
    Running,
    Paused,
    Stopped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub name: String,
    pub os: OsKind,
    pub base_image: String,
    pub ram_mb: u32,
    pub vcpu: u32,
    pub network_mode: NetworkMode,
    /// État du coupe-circuit : `true` = carte réseau connectée.
    pub link_up: bool,
    pub lan_approved: bool,
    pub disk_path: String,
    pub qmp_port: u16,
    pub status: SessionStatus,
    pub created_at: DateTime<Utc>,
    pub last_opened_at: Option<DateTime<Utc>>,
    pub disk_size_bytes: u64,
    #[serde(default)]
    pub pid: Option<u32>,
    /// ISO d'injection actuellement montée (supprimée à l'éjection ou à l'arrêt).
    #[serde(default)]
    pub injected_iso: Option<String>,
    /// Port WebSocket VNC local de la console intégrée (0 = aucune).
    #[serde(default)]
    pub vnc_ws_port: u16,
    #[serde(default)]
    pub vnc_password: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub default_ram_mb: u32,
    pub default_vcpu: u32,
    pub default_network_mode: NetworkMode,
    pub host_reserve_mb: u32,
    pub shutdown_on_exit: bool,
    /// Dossier contenant qemu-system-x86_64 et qemu-img (vide = détection auto).
    pub qemu_dir: String,
    /// `integrated` (console dans Phénix), `gtk` ou `sdl` (fenêtre QEMU).
    pub display: String,
    /// Dossier des images mères, ISO et disques de sessions (vide = dossier de l'application).
    pub storage_dir: String,
    pub autostart: bool,
    /// Garder Phénix dans la zone de notification à la fermeture de la fenêtre.
    pub tray: bool,
    /// Assistant de premier lancement terminé.
    pub setup_done: bool,
    /// Modèle de CPU invité (vide = auto : `host` avec KVM, `max` sinon).
    pub cpu_model: String,
    pub guest_user: String,
    pub guest_password: String,
    pub windows_locale: String,
    pub windows_input_locale: String,
    pub windows_timezone: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            default_ram_mb: 8192,
            default_vcpu: 4,
            default_network_mode: NetworkMode::InternetOnly,
            host_reserve_mb: 4096,
            shutdown_on_exit: true,
            qemu_dir: String::new(),
            display: "integrated".into(),
            storage_dir: String::new(),
            autostart: false,
            tray: true,
            setup_done: false,
            cpu_model: String::new(),
            guest_user: "phenix".into(),
            guest_password: "phenix".into(),
            windows_locale: "fr-FR".into(),
            windows_input_locale: "040c:0000040c".into(),
            windows_timezone: "Romance Standard Time".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BaseStatus {
    Missing,
    Preparing,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BaseImage {
    pub id: String,
    pub os: OsKind,
    pub label: String,
    pub file: String,
    pub status: BaseStatus,
    pub size_bytes: u64,
    pub prepared_at: Option<DateTime<Utc>>,
    pub message: String,
    /// Expiration connue (évaluation Windows : 90 jours après préparation).
    pub expires_at: Option<DateTime<Utc>>,
    /// Chemin absolu du fichier (fixé à la préparation ; vide = dossier de stockage actuel).
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BaseImageView {
    #[serde(flatten)]
    pub base: BaseImage,
    pub sessions_count: usize,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct HostInfo {
    pub os: String,
    pub qemu_path: Option<String>,
    pub qemu_version: Option<String>,
    pub qemu_img_path: Option<String>,
    pub qemu_img_version: Option<String>,
    /// QEMU trouvé dans la copie fournie avec Phénix.
    #[serde(default)]
    pub qemu_bundled: bool,
    /// `kvm`, `whpx`, `whpx-compat` (interruptions émulées) ou `tcg`.
    pub accel: String,
    pub accel_detail: String,
    pub total_ram_mb: u64,
    pub cpu_threads: u32,
    pub data_dir: String,
    pub free_disk_bytes: Option<u64>,
    pub checked: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RamBudget {
    pub total_mb: u64,
    pub reserve_mb: u64,
    pub allocated_mb: u64,
    pub available_mb: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct QmpLogEntry {
    pub at: DateTime<Utc>,
    pub session: String,
    pub command: String,
    pub result: String,
    pub ok: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateSessionRequest {
    pub name: String,
    pub base_image: String,
    pub ram_mb: u32,
    pub vcpu: u32,
    pub network_mode: NetworkMode,
    pub start_now: bool,
    /// Dossier du disque de la session (vide = dossier de stockage par défaut).
    #[serde(default)]
    pub disk_dir: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateConfigRequest {
    pub ram_mb: u32,
    pub vcpu: u32,
    pub network_mode: NetworkMode,
}

#[derive(Debug, Clone, Serialize)]
pub struct PrepProgress {
    pub base_id: String,
    pub stage: String,
    /// 0..1, ou négatif si indéterminé.
    pub progress: f64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DriveInfo {
    pub mount: String,
    pub name: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub removable: bool,
    /// Disque contenant le système d'exploitation.
    pub system: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConsoleInfo {
    pub ws_port: u16,
    pub password: String,
}
