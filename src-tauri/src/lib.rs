//! Phénix — gestionnaire de sessions VM isolées (QEMU / KVM / WHPX).

pub mod commands;
pub mod error;
pub mod host;
pub mod images;
pub mod iso;
pub mod models;
pub mod net;
pub mod qmp;
pub mod state;
pub mod store;
pub mod vm;

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, RwLock};

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager, RunEvent, WindowEvent};

use crate::models::HostInfo;
use crate::state::AppState;
use crate::store::Store;

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .setup(|app| {
            let store = Store::load(app.path().app_data_dir()?)?;
            let settings = store.settings.clone();
            let root = store.paths.storage.clone();
            let state = Arc::new(AppState {
                app: app.handle().clone(),
                store: Mutex::new(store),
                host: RwLock::new(HostInfo::default()),
                vms: Mutex::new(HashMap::new()),
                log: Mutex::new(VecDeque::new()),
                prep: Mutex::new(HashMap::new()),
                prep_consoles: Mutex::new(HashMap::new()),
            });
            app.manage(state.clone());
            build_tray(app.handle())?;
            if std::env::args().any(|a| a == "--minimized") {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.hide();
                }
            }

            // Détection de l'hôte puis reprise des VM restées actives.
            tauri::async_runtime::spawn(async move {
                let info = host::detect(&settings, &root).await;
                *state.host.write().unwrap() = info.clone();
                let _ = state.app.emit("host-changed", info);
                vm::adopt_running(&state).await;
                state.emit_sessions();
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            // Fermer la fenêtre principale la range dans la zone de notification (VM conservées).
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    let tray = window
                        .app_handle()
                        .try_state::<Arc<AppState>>()
                        .map(|s| s.store.lock().unwrap().settings.tray)
                        .unwrap_or(false);
                    if tray {
                        api.prevent_close();
                        let _ = window.hide();
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_host_info,
            commands::refresh_host,
            commands::get_settings,
            commands::save_settings,
            commands::get_ram_budget,
            commands::list_drives,
            commands::free_space,
            commands::storage_dir,
            commands::install_qemu,
            commands::enable_whpx,
            commands::get_console,
            commands::get_prep_console,
            commands::detach_console,
            commands::list_sessions,
            commands::create_session,
            commands::start_session,
            commands::reconnect_session,
            commands::stop_session,
            commands::pause_session,
            commands::set_internet,
            commands::cut_all_internet,
            commands::update_session_config,
            commands::reset_session,
            commands::delete_session,
            commands::inject_files,
            commands::eject_files,
            commands::get_qmp_log,
            commands::list_base_images,
            commands::prepare_linux_base,
            commands::prepare_windows_base,
            commands::cancel_base_prep,
            commands::delete_base_image,
        ])
        .build(tauri::generate_context!())
        .expect("erreur au lancement de Phénix");

    app.run(|handle, event| {
        if let RunEvent::ExitRequested { .. } = event {
            if let Some(state) = handle.try_state::<Arc<AppState>>() {
                let state = state.inner().clone();
                tauri::async_runtime::block_on(vm::shutdown_all(&state));
            }
        }
    });
}

fn show_main(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// Icône de la zone de notification : ouvrir, couper Internet partout, quitter.
fn build_tray(app: &tauri::AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Ouvrir Phénix", true, None::<&str>)?;
    let cut = MenuItem::with_id(app, "cut", "Couper Internet partout", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quitter Phénix", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &cut, &quit])?;
    let mut builder = TrayIconBuilder::with_id("main")
        .tooltip("Phénix — sessions isolées")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_main(app),
            "cut" => {
                if let Some(state) = app.try_state::<Arc<AppState>>() {
                    let state = state.inner().clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = vm::cut_all_internet(&state).await;
                    });
                }
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}
