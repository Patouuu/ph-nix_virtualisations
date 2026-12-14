//! État global de l'application, partagé entre les commandes Tauri et les tâches de fond.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, RwLock};

use chrono::Utc;
use tauri::{AppHandle, Emitter};
use tokio::sync::oneshot;

use crate::models::{BaseImageView, HostInfo, QmpLogEntry, RamBudget, SessionStatus};
use crate::net::NetHandle;
use crate::qmp::QmpClient;
use crate::store::Store;

pub struct RunningVm {
    pub qmp: Arc<QmpClient>,
    pub net: Option<NetHandle>,
    pub pid: Option<u32>,
    /// VM retrouvée au redémarrage de Phénix (pas de processus enfant à surveiller).
    pub adopted: bool,
    /// Demande au surveillant du processus de le tuer.
    pub kill_tx: Mutex<Option<oneshot::Sender<()>>>,
    /// L'invité a demandé un redémarrage : QEMU va s'arrêter et doit être relancé.
    pub reboot: std::sync::atomic::AtomicBool,
}

pub struct AppState {
    pub app: AppHandle,
    pub store: Mutex<Store>,
    pub host: RwLock<HostInfo>,
    pub vms: Mutex<HashMap<String, Arc<RunningVm>>>,
    pub log: Mutex<VecDeque<QmpLogEntry>>,
    /// Préparations d'images en cours : id de base -> drapeau d'annulation.
    pub prep: Mutex<HashMap<String, Arc<AtomicBool>>>,
    /// Écran (VNC local) de la VM de préparation en cours : id de base -> accès.
    pub prep_consoles: Mutex<HashMap<String, crate::models::ConsoleInfo>>,
}

impl AppState {
    pub fn emit_sessions(&self) {
        let list = {
            let mut st = self.store.lock().unwrap();
            st.refresh_disk_sizes();
            st.sessions.clone()
        };
        let _ = self.app.emit("sessions-changed", list);
    }

    pub fn base_views(&self) -> Vec<BaseImageView> {
        let st = self.store.lock().unwrap();
        st.bases
            .iter()
            .map(|b| BaseImageView {
                base: b.clone(),
                sessions_count: st.sessions.iter().filter(|s| s.base_image == b.id).count(),
            })
            .collect()
    }

    pub fn emit_bases(&self) {
        let _ = self.app.emit("bases-changed", self.base_views());
    }

    pub fn log_qmp(&self, session: &str, command: &str, result: Result<String, String>) {
        let (ok, text) = match result {
            Ok(t) => (true, t),
            Err(e) => (false, e),
        };
        let entry = QmpLogEntry { at: Utc::now(), session: session.into(), command: command.into(), result: text, ok };
        {
            let mut log = self.log.lock().unwrap();
            log.push_front(entry.clone());
            log.truncate(200);
        }
        let _ = self.app.emit("qmp-log", entry);
    }

    pub fn vm(&self, id: &str) -> Option<Arc<RunningVm>> {
        self.vms.lock().unwrap().get(id).cloned()
    }

    /// Budget RAM : total hôte − réserve − sessions actives (hors `exclude`).
    pub fn ram_budget(&self, exclude: Option<&str>) -> RamBudget {
        let total_mb = self.host.read().unwrap().total_ram_mb;
        let st = self.store.lock().unwrap();
        let reserve_mb = st.settings.host_reserve_mb as u64;
        let allocated_mb: u64 = st
            .sessions
            .iter()
            .filter(|s| s.status != SessionStatus::Stopped && Some(s.id.as_str()) != exclude)
            .map(|s| s.ram_mb as u64)
            .sum();
        RamBudget {
            total_mb,
            reserve_mb,
            allocated_mb,
            available_mb: total_mb.saturating_sub(reserve_mb).saturating_sub(allocated_mb),
        }
    }
}
