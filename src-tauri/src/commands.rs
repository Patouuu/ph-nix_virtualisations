//! Commandes Tauri appelées par le frontend (`invoke`).

use std::sync::Arc;

use tauri::{Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_autostart::ManagerExt;

use crate::error::AppResult;
use crate::images::{self, WindowsSource};
use crate::models::{
    BaseImageView, ConsoleInfo, CreateSessionRequest, DriveInfo, HostInfo, QmpLogEntry, RamBudget, Session, Settings,
    UpdateConfigRequest,
};
use crate::store::Paths;
use crate::state::AppState;
use crate::{bail, host, vm};

type S<'a> = State<'a, Arc<AppState>>;

// ------------------------------------------------------------------ hôte & paramètres

#[tauri::command]
pub async fn get_host_info(state: S<'_>) -> AppResult<HostInfo> {
    Ok(state.host.read().unwrap().clone())
}

#[tauri::command]
pub async fn refresh_host(state: S<'_>) -> AppResult<HostInfo> {
    let (settings, root) = {
        let st = state.store.lock().unwrap();
        (st.settings.clone(), st.paths.storage.clone())
    };
    let info = host::detect(&settings, &root).await;
    *state.host.write().unwrap() = info.clone();
    let _ = state.app.emit("host-changed", info.clone());
    Ok(info)
}

#[tauri::command]
pub async fn get_settings(state: S<'_>) -> AppResult<Settings> {
    Ok(state.store.lock().unwrap().settings.clone())
}

#[tauri::command]
pub async fn save_settings(state: S<'_>, settings: Settings) -> AppResult<Settings> {
    if settings.default_ram_mb < 512 {
        bail!("La RAM par défaut doit être d'au moins 512 Mo");
    }
    if settings.default_vcpu == 0 {
        bail!("Au moins 1 vCPU par défaut");
    }
    if settings.guest_user.trim().is_empty() || settings.guest_password.is_empty() {
        bail!("L'utilisateur et le mot de passe invités sont obligatoires");
    }
    let mut storage_changed = false;
    let qemu_changed = {
        let mut st = state.store.lock().unwrap();
        if st.settings.storage_dir.trim() != settings.storage_dir.trim() {
            storage_changed = true;
            if !state.prep.lock().unwrap().is_empty() {
                bail!("Attendez la fin des préparations d'images avant de changer le dossier de stockage");
            }
            // Les sessions et images existantes gardent leur chemin absolu ;
            // seules les nouvelles vont dans le nouveau dossier.
            let root = st.paths.root.clone();
            st.paths = Paths::new(root, &settings.storage_dir)
                .map_err(|e| crate::error::AppError::msg(format!("Dossier de stockage inutilisable : {e}")))?;
        }
        let changed = st.settings.qemu_dir != settings.qemu_dir;
        st.settings = settings.clone();
        st.save_settings()?;
        changed
    };
    let autolaunch = state.app.autolaunch();
    let current = autolaunch.is_enabled().unwrap_or(false);
    if settings.autostart != current {
        let r = if settings.autostart { autolaunch.enable() } else { autolaunch.disable() };
        r.map_err(|e| crate::error::AppError::msg(format!("Démarrage automatique : {e}")))?;
    }
    if qemu_changed || storage_changed {
        refresh_host(state).await?;
    }
    Ok(settings)
}

#[tauri::command]
pub async fn get_ram_budget(state: S<'_>, exclude: Option<String>) -> AppResult<RamBudget> {
    Ok(state.ram_budget(exclude.as_deref()))
}

#[tauri::command]
pub async fn list_drives() -> AppResult<Vec<DriveInfo>> {
    Ok(tokio::task::spawn_blocking(host::list_drives).await.unwrap_or_default())
}

#[tauri::command]
pub async fn free_space(path: String) -> AppResult<Option<u64>> {
    Ok(host::free_space_for(std::path::Path::new(&path)))
}

#[tauri::command]
pub async fn storage_dir(state: S<'_>) -> AppResult<String> {
    Ok(state.store.lock().unwrap().paths.storage.display().to_string())
}

#[tauri::command]
pub async fn install_qemu(state: S<'_>) -> AppResult<HostInfo> {
    host::install_qemu().await.map_err(crate::error::AppError::Msg)?;
    refresh_host(state).await
}

#[tauri::command]
pub async fn enable_whpx() -> AppResult<String> {
    host::enable_whpx().await.map_err(crate::error::AppError::Msg)
}

// ------------------------------------------------------------------ sessions

#[tauri::command]
pub async fn list_sessions(state: S<'_>) -> AppResult<Vec<Session>> {
    let mut st = state.store.lock().unwrap();
    st.refresh_disk_sizes();
    Ok(st.sessions.clone())
}

#[tauri::command]
pub async fn create_session(state: S<'_>, req: CreateSessionRequest) -> AppResult<Session> {
    vm::create_session(state.inner(), req).await
}

#[tauri::command]
pub async fn start_session(state: S<'_>, id: String) -> AppResult<()> {
    vm::start_session(state.inner(), &id).await
}

#[tauri::command]
pub async fn reconnect_session(state: S<'_>, id: String) -> AppResult<()> {
    vm::reconnect(state.inner(), &id).await
}

#[tauri::command]
pub async fn get_console(state: S<'_>, id: String) -> AppResult<ConsoleInfo> {
    vm::console(state.inner(), &id).await
}

/// Écran de la VM qui prépare une image de base (installation Windows…).
#[tauri::command]
pub async fn get_prep_console(state: S<'_>, base_id: String) -> AppResult<ConsoleInfo> {
    state
        .prep_consoles
        .lock()
        .unwrap()
        .get(&base_id)
        .cloned()
        .ok_or_else(|| crate::error::AppError::msg("La VM de préparation n'a pas encore démarré"))
}

/// Ouvre la console d'une session dans une fenêtre séparée.
#[tauri::command]
pub async fn detach_console(state: S<'_>, id: String) -> AppResult<()> {
    let name = state.store.lock().unwrap().session(&id).map(|s| s.name.clone()).unwrap_or_default();
    let label = format!("console-{id}");
    if let Some(w) = state.app.get_webview_window(&label) {
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    WebviewWindowBuilder::new(&state.app, &label, WebviewUrl::App(format!("index.html#console/{id}").into()))
        .title(format!("{name} — Phénix"))
        .inner_size(1280.0, 800.0)
        .build()
        .map_err(|e| crate::error::AppError::msg(e.to_string()))?;
    Ok(())
}

#[tauri::command]
pub async fn stop_session(state: S<'_>, id: String, force: bool) -> AppResult<()> {
    vm::stop_session(state.inner(), &id, force).await
}

#[tauri::command]
pub async fn pause_session(state: S<'_>, id: String, paused: bool) -> AppResult<()> {
    vm::set_paused(state.inner(), &id, paused).await
}

#[tauri::command]
pub async fn set_internet(state: S<'_>, id: String, up: bool) -> AppResult<()> {
    vm::set_internet(state.inner(), &id, up).await
}

#[tauri::command]
pub async fn cut_all_internet(state: S<'_>) -> AppResult<usize> {
    vm::cut_all_internet(state.inner()).await
}

#[tauri::command]
pub async fn update_session_config(state: S<'_>, id: String, req: UpdateConfigRequest) -> AppResult<()> {
    vm::update_config(state.inner(), &id, req)
}

#[tauri::command]
pub async fn reset_session(state: S<'_>, id: String) -> AppResult<()> {
    vm::reset_session(state.inner(), &id).await
}

#[tauri::command]
pub async fn delete_session(state: S<'_>, id: String) -> AppResult<()> {
    vm::delete_session(state.inner(), &id).await
}

#[tauri::command]
pub async fn inject_files(state: S<'_>, id: String, files: Vec<String>) -> AppResult<String> {
    vm::inject_files(state.inner(), &id, files).await
}

#[tauri::command]
pub async fn eject_files(state: S<'_>, id: String) -> AppResult<()> {
    vm::eject(state.inner(), &id).await
}

#[tauri::command]
pub async fn get_qmp_log(state: S<'_>) -> AppResult<Vec<QmpLogEntry>> {
    Ok(state.log.lock().unwrap().iter().cloned().collect())
}

// ------------------------------------------------------------------ images de base

#[tauri::command]
pub async fn list_base_images(state: S<'_>) -> AppResult<Vec<BaseImageView>> {
    state.store.lock().unwrap().refresh_disk_sizes();
    Ok(state.base_views())
}

#[tauri::command]
pub async fn prepare_linux_base(state: S<'_>, base_id: String) -> AppResult<()> {
    images::prepare_linux(state.inner(), &base_id)
}

#[tauri::command]
pub async fn prepare_windows_base(state: S<'_>, base_id: String, source: WindowsSource) -> AppResult<()> {
    images::prepare_windows(state.inner(), &base_id, source)
}

#[tauri::command]
pub async fn cancel_base_prep(state: S<'_>, base_id: String) -> AppResult<()> {
    images::cancel(state.inner(), &base_id);
    Ok(())
}

#[tauri::command]
pub async fn delete_base_image(state: S<'_>, base_id: String) -> AppResult<()> {
    images::delete_base(state.inner(), &base_id)
}
