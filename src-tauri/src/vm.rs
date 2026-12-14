//! Cycle de vie des sessions : disques qcow2 (Copy-on-Write), lancement QEMU,
//! coupe-circuit réseau, arrêt, réinitialisation, suppression, injection de fichiers.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use tokio::io::AsyncReadExt;
use tokio::sync::oneshot;

use crate::bail;
use crate::error::{AppError, AppResult};
use crate::host::{self, command};
use crate::iso::{self, IsoEntry, IsoSource};
use crate::models::{
    BaseStatus, ConsoleInfo, CreateSessionRequest, HostInfo, NetworkMode, OsKind, Session, SessionStatus, Settings,
    UpdateConfigRequest,
};
use crate::net;
use crate::qmp::{EventHandler, QmpClient, QmpEvent};
use crate::state::{AppState, RunningVm};

const GUEST_MAC: &str = "52:54:00:12:34:56";

// ------------------------------------------------------------------ outils

pub async fn run_tool(bin: &Path, args: &[String]) -> AppResult<String> {
    let out = command(bin)
        .args(crate::host::qemu_args(args))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| AppError::msg(format!("Impossible de lancer {} : {e}", bin.display())))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("{} a échoué : {}", bin.file_name().unwrap_or_default().to_string_lossy(), err.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

fn qemu_img(state: &AppState) -> AppResult<PathBuf> {
    state
        .host
        .read()
        .unwrap()
        .qemu_img_path
        .clone()
        .map(PathBuf::from)
        .ok_or_else(|| AppError::msg("qemu-img introuvable : installez QEMU ou indiquez son dossier dans les paramètres"))
}

fn qemu_system(state: &AppState) -> AppResult<PathBuf> {
    state
        .host
        .read()
        .unwrap()
        .qemu_path
        .clone()
        .map(PathBuf::from)
        .ok_or_else(|| AppError::msg("qemu-system-x86_64 introuvable : installez QEMU ou indiquez son dossier dans les paramètres"))
}

/// Crée le clone Copy-on-Write de la session à partir de l'image mère.
pub async fn create_overlay(state: &AppState, base: &Path, disk: &Path) -> AppResult<()> {
    let img = qemu_img(state)?;
    let base_abs = std::fs::canonicalize(base).unwrap_or_else(|_| base.to_path_buf());
    let base_str = base_abs.display().to_string();
    // canonicalize sous Windows produit un préfixe \\?\ que QEMU n'accepte pas.
    let base_str = base_str.strip_prefix(r"\\?\").unwrap_or(&base_str).to_string();
    run_tool(
        &img,
        &[
            "create".into(),
            "-f".into(),
            "qcow2".into(),
            "-F".into(),
            "qcow2".into(),
            "-b".into(),
            base_str,
            disk.display().to_string(),
        ],
    )
    .await?;
    Ok(())
}

pub(crate) fn free_port() -> AppResult<u16> {
    let l = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    Ok(l.local_addr()?.port())
}

fn escape_opt(s: &str) -> String {
    s.replace(',', ",,")
}

/// Fenêtre QEMU séparée (installation Windows, ou mode d'affichage `gtk` / `sdl`).
pub fn display_args(settings: &Settings) -> Vec<String> {
    let backend = if settings.display == "sdl" { "sdl" } else { "gtk" };
    vec!["-display".into(), format!("{backend},window-close=off")]
}

pub fn integrated_display(settings: &Settings) -> bool {
    settings.display != "gtk" && settings.display != "sdl"
}

/// Ports de la console intégrée : (numéro d'écran VNC, port WebSocket).
pub(crate) fn vnc_ports() -> AppResult<(u16, u16)> {
    for display in 20..400u16 {
        if std::net::TcpListener::bind(("127.0.0.1", 5900 + display)).is_ok() {
            return Ok((display, free_port()?));
        }
    }
    bail!("Aucun port VNC local disponible")
}

pub(crate) fn random_password() -> String {
    use rand::distr::{Alphanumeric, SampleString};
    Alphanumeric.sample_string(&mut rand::rng(), 8)
}

pub fn cpu_model(settings: &Settings, host: &HostInfo) -> String {
    if !settings.cpu_model.trim().is_empty() {
        settings.cpu_model.trim().to_string()
    } else if host.accel == "kvm" {
        "host".into()
    } else {
        "max".into()
    }
}

/// Construit la ligne de commande QEMU d'une session.
pub fn build_args(
    s: &Session,
    settings: &Settings,
    host: &HostInfo,
    qmp_port: u16,
    net_port: Option<u16>,
    vnc: Option<(u16, u16)>,
) -> Vec<String> {
    let mut a: Vec<String> = vec!["-nodefaults".into(), "-machine".into(), "q35".into()];
    a.extend(host::accel_args(&host.accel));
    a.extend([
        "-name".into(),
        format!("guest={}", escape_opt(&s.name)),
        "-m".into(),
        s.ram_mb.to_string(),
        "-smp".into(),
        s.vcpu.to_string(),
        "-cpu".into(),
        cpu_model(settings, host),
        "-drive".into(),
        format!("file={},if=none,id=hd0,format=qcow2,discard=unmap", escape_opt(&s.disk_path)),
    ]);
    match s.os {
        OsKind::Linux => a.extend(["-device".into(), "virtio-blk-pci,drive=hd0,bootindex=0".into()]),
        OsKind::Windows => a.extend(["-device".into(), "ide-hd,drive=hd0,bus=ide.0,bootindex=0".into()]),
    }
    // Lecteur CD vide, utilisé uniquement pour l'injection ponctuelle de fichiers.
    a.extend([
        "-drive".into(),
        "if=none,id=cd0,media=cdrom,readonly=on".into(),
        "-device".into(),
        "ide-cd,drive=cd0,id=cdrom0,bus=ide.1".into(),
    ]);
    let nic = match s.os {
        OsKind::Linux => "virtio-net-pci",
        OsKind::Windows => "e1000e",
    };
    match s.network_mode {
        NetworkMode::Offline => a.extend(["-nic".into(), "none".into()]),
        NetworkMode::InternetOnly => {
            let port = net_port.unwrap_or(0);
            a.extend([
                "-netdev".into(),
                format!("stream,id=net0,server=off,addr.type=inet,addr.host=127.0.0.1,addr.port={port}"),
                "-device".into(),
                format!("{nic},netdev=net0,mac={GUEST_MAC}"),
            ]);
        }
        NetworkMode::LanApproved => a.extend([
            "-netdev".into(),
            "user,id=net0".into(),
            "-device".into(),
            format!("{nic},netdev=net0,mac={GUEST_MAC}"),
        ]),
    }
    a.extend([
        "-device".into(),
        "qemu-xhci".into(),
        "-device".into(),
        "usb-tablet".into(),
        "-vga".into(),
        "std".into(),
        "-rtc".into(),
        if s.os == OsKind::Windows { "base=localtime".into() } else { "base=utc".into() },
    ]);
    match vnc {
        // Console intégrée : VNC local protégé par mot de passe, exposé en WebSocket à Phénix.
        Some((display, ws)) => a.extend([
            "-display".into(),
            "none".into(),
            "-vnc".into(),
            format!("127.0.0.1:{display},websocket=127.0.0.1:{ws},password=on"),
        ]),
        None => a.extend(display_args(settings)),
    }
    a.extend(["-qmp".into(), format!("tcp:127.0.0.1:{qmp_port},server=on,wait=off"), "-S".into()]);
    a
}

fn snapshot(state: &AppState, id: &str) -> AppResult<(Session, Settings, HostInfo)> {
    let st = state.store.lock().unwrap();
    let s = st.session(id).cloned().ok_or_else(|| AppError::msg("Session introuvable"))?;
    Ok((s, st.settings.clone(), state.host.read().unwrap().clone()))
}

fn update_session(state: &AppState, id: &str, f: impl FnOnce(&mut Session)) -> AppResult<()> {
    {
        let mut st = state.store.lock().unwrap();
        let s = st.session_mut(id).ok_or_else(|| AppError::msg("Session introuvable"))?;
        f(s);
        st.save_sessions()?;
    }
    state.emit_sessions();
    Ok(())
}

fn remove_file_retry(path: &str) {
    for _ in 0..10 {
        if std::fs::remove_file(path).is_ok() || !Path::new(path).exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn validate_resources(state: &AppState, ram_mb: u32, vcpu: u32) -> AppResult<()> {
    if ram_mb < 512 {
        bail!("La RAM doit être d'au moins 512 Mo");
    }
    let threads = state.host.read().unwrap().cpu_threads.max(1);
    if vcpu == 0 || vcpu > threads {
        bail!("Le nombre de vCPU doit être compris entre 1 et {threads}");
    }
    let total = state.host.read().unwrap().total_ram_mb;
    let reserve = state.store.lock().unwrap().settings.host_reserve_mb as u64;
    if total > 0 && ram_mb as u64 > total.saturating_sub(reserve) {
        bail!("{ram_mb} Mo dépasse la RAM utilisable de l'hôte ({} Mo après réserve)", total.saturating_sub(reserve));
    }
    Ok(())
}

// ------------------------------------------------------------------ création

pub async fn create_session(state: &Arc<AppState>, req: CreateSessionRequest) -> AppResult<Session> {
    let name = req.name.trim().to_string();
    if name.is_empty() {
        bail!("Le nom de la session est obligatoire");
    }
    validate_resources(state, req.ram_mb, req.vcpu)?;
    let (base, base_path, disk_path, id) = {
        let st = state.store.lock().unwrap();
        if st.sessions.iter().any(|s| s.name.eq_ignore_ascii_case(&name)) {
            bail!("Une session nommée « {name} » existe déjà");
        }
        let base = st.base(&req.base_image).cloned().ok_or_else(|| AppError::msg("Image de base inconnue"))?;
        if base.status != BaseStatus::Ready {
            bail!("L'image « {} » n'est pas prête : préparez-la dans l'onglet Images de base", base.label);
        }
        let id = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
        let base_path = st.base_path(&base);
        let disk_path = match req.disk_dir.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
            Some(dir) => {
                let dir = PathBuf::from(dir);
                std::fs::create_dir_all(&dir)
                    .map_err(|e| AppError::msg(format!("Dossier {} inutilisable : {e}", dir.display())))?;
                dir.join(format!("{id}.qcow2"))
            }
            None => st.paths.session_disk(&id),
        };
        (base, base_path, disk_path, id)
    };
    create_overlay(state, &base_path, &disk_path).await?;
    let session = Session {
        id: id.clone(),
        name,
        os: base.os,
        base_image: base.id.clone(),
        ram_mb: req.ram_mb,
        vcpu: req.vcpu,
        network_mode: req.network_mode,
        link_up: req.network_mode != NetworkMode::Offline,
        lan_approved: req.network_mode == NetworkMode::LanApproved,
        disk_path: disk_path.display().to_string(),
        qmp_port: 0,
        status: SessionStatus::Stopped,
        created_at: Utc::now(),
        last_opened_at: None,
        disk_size_bytes: std::fs::metadata(&disk_path).map(|m| m.len()).unwrap_or(0),
        pid: None,
        injected_iso: None,
        vnc_ws_port: 0,
        vnc_password: None,
    };
    {
        let mut st = state.store.lock().unwrap();
        st.sessions.push(session.clone());
        st.save_sessions()?;
    }
    state.emit_sessions();
    state.emit_bases();
    if req.start_now {
        start_session(state, &id).await?;
    }
    Ok(session)
}

// ------------------------------------------------------------------ démarrage

fn event_handler(state: &Arc<AppState>, id: &str) -> EventHandler {
    let state = state.clone();
    let id = id.to_string();
    Arc::new(move |ev| match ev {
        QmpEvent::Event(name, data) => match name.as_str() {
            "STOP" => set_status_if_running(&state, &id, SessionStatus::Paused),
            "RESUME" => set_status_if_running(&state, &id, SessionStatus::Running),
            "SHUTDOWN" if is_reboot(&data) => {
                if let Some(vm) = state.vm(&id) {
                    vm.reboot.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                state.log_qmp(&id, "événement SHUTDOWN", Ok("redémarrage de l'invité : relance de QEMU".into()));
            }
            "SHUTDOWN" | "POWERDOWN" => state.log_qmp(&id, &format!("événement {name}"), Ok("arrêt en cours".into())),
            _ => {}
        },
        QmpEvent::Closed => {
            // Pour une VM retrouvée au redémarrage, la fermeture QMP signale sa fin.
            if let Some(vm) = state.vm(&id).filter(|v| v.adopted) {
                if vm.reboot.load(std::sync::atomic::Ordering::SeqCst) {
                    let (state, id) = (state.clone(), id.clone());
                    tokio::spawn(relaunch_after_reboot(state, id));
                } else {
                    on_exit(&state, &id);
                }
            }
        }
    })
}

fn set_status_if_running(state: &Arc<AppState>, id: &str, status: SessionStatus) {
    if state.vm(id).is_none() {
        return;
    }
    let _ = update_session(state, id, |s| {
        if s.status != SessionStatus::Stopped {
            s.status = status;
        }
    });
}

/// Raison d'un événement SHUTDOWN qui correspond à un redémarrage (`-action reboot=shutdown`).
pub(crate) fn is_reboot(data: &serde_json::Value) -> bool {
    data.get("reason").and_then(|r| r.as_str()).map(|r| r.contains("reset")).unwrap_or(false)
}

/// L'invité a redémarré : QEMU s'est arrêté, on relance un processus neuf sur le même disque.
/// (Futur « boxé » : `launch` et cette fonction s'appellent mutuellement.)
fn relaunch_after_reboot(state: Arc<AppState>, id: String) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    Box::pin(async move {
        let vm = state.vms.lock().unwrap().remove(&id);
        drop(vm); // ferme l'ancienne pile réseau
        if let Err(e) = launch(&state, &id).await {
            state.log_qmp(&id, "relance après redémarrage", Err(e.to_string()));
            on_exit(&state, &id);
        }
    })
}

/// Fin du processus QEMU : nettoyage et passage à l'état arrêté.
pub fn on_exit(state: &Arc<AppState>, id: &str) {
    let vm = state.vms.lock().unwrap().remove(id);
    drop(vm); // arrête la pile réseau éventuelle
    let mut iso = None;
    let _ = update_session(state, id, |s| {
        s.status = SessionStatus::Stopped;
        s.pid = None;
        s.vnc_ws_port = 0;
        s.vnc_password = None;
        iso = s.injected_iso.take();
    });
    if let Some(p) = iso {
        remove_file_retry(&p);
    }
    state.log_qmp(id, "fin du processus QEMU", Ok("session arrêtée".into()));
}

pub async fn start_session(state: &Arc<AppState>, id: &str) -> AppResult<()> {
    let (session, _, _) = snapshot(state, id)?;
    if session.status != SessionStatus::Stopped || state.vm(id).is_some() {
        return reconnect(state, id).await;
    }
    launch(state, id).await
}

/// Lance le processus QEMU d'une session (démarrage ou relance après redémarrage de l'invité).
async fn launch(state: &Arc<AppState>, id: &str) -> AppResult<()> {
    let (session, settings, host) = snapshot(state, id)?;
    let qemu = qemu_system(state)?;
    let budget = state.ram_budget(Some(id));
    if session.ram_mb as u64 > budget.available_mb {
        bail!(
            "Garde-fou RAM : {} Mo demandés, {} Mo disponibles (réserve hôte {} Mo, {} Mo déjà alloués)",
            session.ram_mb,
            budget.available_mb,
            budget.reserve_mb,
            budget.allocated_mb
        );
    }

    // Disque : recréé depuis l'image mère s'il a disparu.
    let (base_file, base_ready) = {
        let st = state.store.lock().unwrap();
        let b = st.base(&session.base_image);
        (b.map(|b| st.base_path(b)), b.map(|b| b.status == BaseStatus::Ready).unwrap_or(false))
    };
    let base_file = base_file.ok_or_else(|| AppError::msg("Image de base inconnue"))?;
    if !base_ready || !base_file.exists() {
        bail!("L'image de base de cette session est introuvable : le clone ne peut pas démarrer");
    }
    if !Path::new(&session.disk_path).exists() {
        create_overlay(state, &base_file, Path::new(&session.disk_path)).await?;
    }

    let net = if session.network_mode == NetworkMode::InternetOnly {
        Some(net::start(session.link_up).await?)
    } else {
        None
    };
    let qmp_port = free_port()?;
    let vnc = if integrated_display(&settings) { Some(vnc_ports()?) } else { None };
    let vnc_password = random_password();
    let args = build_args(&session, &settings, &host, qmp_port, net.as_ref().map(|n| n.port), vnc);

    let mut child = crate::host::qemu_command(&qemu)
        .args(crate::host::qemu_args(&args))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| AppError::msg(format!("Lancement de QEMU impossible : {e}")))?;
    let pid = child.id();

    // Collecte de stderr (pour les messages d'erreur).
    let stderr_buf = Arc::new(Mutex::new(String::new()));
    if let Some(mut err) = child.stderr.take() {
        let buf = stderr_buf.clone();
        tokio::spawn(async move {
            let mut chunk = [0u8; 2048];
            while let Ok(n) = err.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                let mut b = buf.lock().unwrap();
                b.push_str(&String::from_utf8_lossy(&chunk[..n]));
                if b.len() > 8192 {
                    let cut = b.len() - 8192;
                    b.drain(..cut);
                }
            }
        });
    }

    let connect = QmpClient::connect(qmp_port, Duration::from_secs(20), event_handler(state, id));
    tokio::pin!(connect);
    let qmp = tokio::select! {
        r = &mut connect => r,
        _ = child.wait() => {
            tokio::time::sleep(Duration::from_millis(200)).await;
            let err = stderr_buf.lock().unwrap().trim().to_string();
            Err(AppError::msg(format!("QEMU s'est arrêté au démarrage : {}", if err.is_empty() { "aucun détail" } else { &err })))
        }
    };
    let qmp = match qmp {
        Ok(q) => q,
        Err(e) => {
            let _ = child.kill().await;
            return Err(e);
        }
    };
    state.log_qmp(id, "qmp_capabilities", Ok(format!("connecté sur 127.0.0.1:{qmp_port}")));
    if vnc.is_some() {
        if let Err(e) = qmp.set_vnc_password(&vnc_password).await {
            let _ = child.kill().await;
            return Err(e);
        }
    }

    // Coupe-circuit appliqué avant que l'invité ne démarre (lancement avec -S).
    if session.network_mode != NetworkMode::Offline {
        let r = qmp.set_link(session.link_up).await;
        state.log_qmp(id, &format!("set_link net0 up={}", session.link_up), r.as_ref().map(|_| "{}".to_string()).map_err(|e| e.to_string()));
        if let Err(e) = r {
            let _ = child.kill().await;
            return Err(e);
        }
    }
    if let Err(e) = qmp.cont().await {
        let _ = child.kill().await;
        return Err(e);
    }

    let (kill_tx, kill_rx) = oneshot::channel::<()>();
    let vm = Arc::new(RunningVm { qmp, net, pid, adopted: false, kill_tx: Mutex::new(Some(kill_tx)), reboot: Default::default() });
    state.vms.lock().unwrap().insert(id.to_string(), vm);

    // Surveillance du processus.
    let st2 = state.clone();
    let id2 = id.to_string();
    tokio::spawn(async move {
        let killed = tokio::select! {
            _ = child.wait() => false,
            _ = kill_rx => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                true
            }
        };
        let reboot = st2.vm(&id2).map(|v| v.reboot.load(std::sync::atomic::Ordering::SeqCst)).unwrap_or(false);
        if reboot && !killed {
            relaunch_after_reboot(st2, id2).await;
        } else {
            on_exit(&st2, &id2);
        }
    });

    update_session(state, id, |s| {
        s.status = SessionStatus::Running;
        s.pid = pid;
        s.qmp_port = qmp_port;
        s.last_opened_at = Some(Utc::now());
        s.vnc_ws_port = vnc.map(|v| v.1).unwrap_or(0);
        s.vnc_password = vnc.map(|_| vnc_password.clone());
    })?;
    Ok(())
}

/// Accès à la console intégrée (démarre la session si besoin).
pub async fn console(state: &Arc<AppState>, id: &str) -> AppResult<ConsoleInfo> {
    if state.vm(id).is_none() {
        start_session(state, id).await?;
    }
    let (s, _, _) = snapshot(state, id)?;
    match (s.vnc_ws_port, s.vnc_password) {
        (port, Some(password)) if port != 0 => {
            update_session(state, id, |x| x.last_opened_at = Some(Utc::now()))?;
            Ok(ConsoleInfo { ws_port: port, password })
        }
        _ => bail!("Cette session s'affiche dans une fenêtre QEMU séparée (mode d'affichage choisi dans les paramètres)"),
    }
}

/// Ramène la fenêtre de la VM au premier plan (ou la démarre si elle est arrêtée).
pub async fn reconnect(state: &Arc<AppState>, id: &str) -> AppResult<()> {
    let Some(vm) = state.vm(id) else {
        return Box::pin(start_session(state, id)).await;
    };
    update_session(state, id, |s| s.last_opened_at = Some(Utc::now()))?;
    if snapshot(state, id)?.0.vnc_ws_port != 0 {
        return Ok(()); // console intégrée : l'interface ouvre l'onglet
    }
    if let Some(pid) = vm.pid {
        if focus_window(pid) {
            return Ok(());
        }
    }
    bail!("La VM tourne mais sa fenêtre n'a pas pu être ramenée au premier plan : cherchez la fenêtre QEMU dans la barre des tâches")
}

#[cfg(windows)]
fn focus_window(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindow, GetWindowThreadProcessId, IsWindowVisible, SetForegroundWindow, ShowWindow, GW_OWNER,
        SW_RESTORE,
    };

    struct Ctx {
        pid: u32,
        found: HWND,
    }

    unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> BOOL {
        let ctx = &mut *(lp as *mut Ctx);
        let mut p = 0u32;
        GetWindowThreadProcessId(hwnd, &mut p);
        if p == ctx.pid && IsWindowVisible(hwnd) != 0 && GetWindow(hwnd, GW_OWNER).is_null() {
            ctx.found = hwnd;
            return 0;
        }
        1
    }

    let mut ctx = Ctx { pid, found: std::ptr::null_mut() };
    unsafe {
        EnumWindows(Some(cb), &mut ctx as *mut Ctx as LPARAM);
        if ctx.found.is_null() {
            return false;
        }
        ShowWindow(ctx.found, SW_RESTORE);
        SetForegroundWindow(ctx.found);
    }
    true
}

#[cfg(not(windows))]
fn focus_window(_pid: u32) -> bool {
    // Pas d'API portable sous Linux : la fenêtre QEMU reste ouverte pendant la session.
    true
}

// ------------------------------------------------------------------ pilotage

fn running_vm(state: &AppState, id: &str) -> AppResult<Arc<RunningVm>> {
    state.vm(id).ok_or_else(|| AppError::msg("La session n'est pas en cours d'exécution"))
}

pub async fn stop_session(state: &Arc<AppState>, id: &str, force: bool) -> AppResult<()> {
    let vm = running_vm(state, id)?;
    if !force {
        let r = vm.qmp.system_powerdown().await;
        state.log_qmp(id, "system_powerdown", r.as_ref().map(|_| "{}".into()).map_err(|e| e.to_string()));
        return r;
    }
    let r = vm.qmp.quit().await;
    state.log_qmp(id, "quit", r.as_ref().map(|_| "{}".into()).map_err(|e| e.to_string()));
    // Si QEMU ne s'est pas arrêté en 3 s : arrêt du processus.
    for _ in 0..30 {
        if state.vm(id).is_none() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    if let Some(tx) = vm.kill_tx.lock().unwrap().take() {
        let _ = tx.send(());
    } else if let Some(pid) = vm.pid {
        kill_pid(pid);
        on_exit(state, id);
    }
    Ok(())
}

fn kill_pid(pid: u32) {
    use sysinfo::{Pid, ProcessesToUpdate, System};
    let mut sys = System::new();
    let p = Pid::from_u32(pid);
    sys.refresh_processes(ProcessesToUpdate::Some(&[p]), true);
    if let Some(proc_) = sys.process(p) {
        proc_.kill();
    }
}

pub async fn set_paused(state: &Arc<AppState>, id: &str, paused: bool) -> AppResult<()> {
    let vm = running_vm(state, id)?;
    let (cmd, r) = if paused { ("stop", vm.qmp.stop().await) } else { ("cont", vm.qmp.cont().await) };
    state.log_qmp(id, cmd, r.as_ref().map(|_| "{}".into()).map_err(|e| e.to_string()));
    r?;
    update_session(state, id, |s| s.status = if paused { SessionStatus::Paused } else { SessionStatus::Running })
}

/// Coupe-circuit Internet à chaud.
pub async fn set_internet(state: &Arc<AppState>, id: &str, up: bool) -> AppResult<()> {
    let (session, _, _) = snapshot(state, id)?;
    if session.network_mode == NetworkMode::Offline {
        bail!("Cette session n'a pas de carte réseau (mode offline)");
    }
    if let Some(vm) = state.vm(id) {
        // Coupure : la pile filtrante d'abord (immédiat), puis la carte réseau.
        if !up {
            if let Some(n) = &vm.net {
                n.set_enabled(false);
            }
        }
        let r = vm.qmp.set_link(up).await;
        state.log_qmp(id, &format!("set_link net0 up={up}"), r.as_ref().map(|_| "{}".into()).map_err(|e| e.to_string()));
        r?;
        if up {
            if let Some(n) = &vm.net {
                n.set_enabled(true);
            }
        }
    }
    update_session(state, id, |s| s.link_up = up)
}

pub async fn cut_all_internet(state: &Arc<AppState>) -> AppResult<usize> {
    let ids: Vec<String> = {
        let st = state.store.lock().unwrap();
        st.sessions
            .iter()
            .filter(|s| s.link_up && s.network_mode != NetworkMode::Offline)
            .map(|s| s.id.clone())
            .collect()
    };
    let mut n = 0;
    let mut errors = Vec::new();
    for id in ids {
        match set_internet(state, &id, false).await {
            Ok(()) => n += 1,
            Err(e) => errors.push(e.to_string()),
        }
    }
    if !errors.is_empty() {
        bail!("Coupure partielle : {}", errors.join(" ; "));
    }
    Ok(n)
}

// ------------------------------------------------------------------ configuration

pub fn update_config(state: &Arc<AppState>, id: &str, req: UpdateConfigRequest) -> AppResult<()> {
    if state.vm(id).is_some() {
        bail!("Arrêtez la session avant de modifier sa configuration");
    }
    validate_resources(state, req.ram_mb, req.vcpu)?;
    update_session(state, id, |s| {
        s.ram_mb = req.ram_mb;
        s.vcpu = req.vcpu;
        if s.network_mode == NetworkMode::Offline && req.network_mode != NetworkMode::Offline {
            s.link_up = true;
        }
        s.network_mode = req.network_mode;
        s.lan_approved = req.network_mode == NetworkMode::LanApproved;
    })
}

pub async fn reset_session(state: &Arc<AppState>, id: &str) -> AppResult<()> {
    if state.vm(id).is_some() {
        bail!("Arrêtez la session avant de la réinitialiser");
    }
    let (session, _, _) = snapshot(state, id)?;
    let base_file = {
        let st = state.store.lock().unwrap();
        let b = st.base(&session.base_image).ok_or_else(|| AppError::msg("Image de base inconnue"))?;
        if b.status != BaseStatus::Ready {
            bail!("L'image de base n'est pas prête");
        }
        st.base_path(b)
    };
    if Path::new(&session.disk_path).exists() {
        std::fs::remove_file(&session.disk_path)?;
    }
    create_overlay(state, &base_file, Path::new(&session.disk_path)).await?;
    state.log_qmp(id, "réinitialisation", Ok("clone qcow2 recréé depuis l'image mère".into()));
    update_session(state, id, |_| {})
}

pub async fn delete_session(state: &Arc<AppState>, id: &str) -> AppResult<()> {
    if state.vm(id).is_some() {
        stop_session(state, id, true).await?;
        for _ in 0..100 {
            if state.vm(id).is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if state.vm(id).is_some() {
            bail!("Le processus QEMU ne s'est pas arrêté : suppression annulée");
        }
    }
    let session = {
        let mut st = state.store.lock().unwrap();
        let idx = st.sessions.iter().position(|s| s.id == id).ok_or_else(|| AppError::msg("Session introuvable"))?;
        let s = st.sessions.remove(idx);
        st.save_sessions()?;
        s
    };
    // Le processus vient de s'arrêter : Windows peut garder le fichier verrouillé un instant.
    let disk = session.disk_path.clone();
    tokio::task::spawn_blocking(move || remove_file_retry(&disk)).await.ok();
    if let Some(iso) = session.injected_iso {
        remove_file_retry(&iso);
    }
    if Path::new(&session.disk_path).exists() {
        bail!("Session retirée, mais le disque {} n'a pas pu être supprimé : supprimez-le manuellement", session.disk_path);
    }
    state.emit_sessions();
    state.emit_bases();
    Ok(())
}

// ------------------------------------------------------------------ injection de fichiers

pub async fn inject_files(state: &Arc<AppState>, id: &str, files: Vec<String>) -> AppResult<String> {
    let vm = running_vm(state, id)?;
    if files.is_empty() {
        bail!("Aucun fichier choisi");
    }
    let mut entries = Vec::new();
    for f in &files {
        let p = PathBuf::from(f);
        if !p.is_file() {
            bail!("{f} n'est pas un fichier");
        }
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "fichier".into());
        entries.push(IsoEntry { name, source: IsoSource::File(p) });
    }
    if state.store.lock().unwrap().session(id).and_then(|s| s.injected_iso.clone()).is_some() {
        eject(state, id).await?;
    }
    let iso_path = {
        let st = state.store.lock().unwrap();
        st.paths.tmp_dir.join(format!("inject-{id}-{}.iso", Utc::now().format("%Y%m%d%H%M%S")))
    };
    let out = iso_path.clone();
    tokio::task::spawn_blocking(move || iso::build_iso(&out, "PHENIX_INJECT", &entries))
        .await
        .map_err(|e| AppError::msg(e.to_string()))??;
    let iso_str = iso_path.display().to_string();
    let r = vm.qmp.change_cdrom(&crate::host::ascii_path(&iso_str)).await;
    state.log_qmp(id, "blockdev-change-medium cdrom0", r.as_ref().map(|_| format!("{} fichier(s)", files.len())).map_err(|e| e.to_string()));
    if let Err(e) = r {
        remove_file_retry(&iso_str);
        return Err(e);
    }
    update_session(state, id, |s| s.injected_iso = Some(iso_str.clone()))?;
    Ok(iso_str)
}

pub async fn eject(state: &Arc<AppState>, id: &str) -> AppResult<()> {
    let vm = running_vm(state, id)?;
    let r = vm.qmp.eject_cdrom().await;
    state.log_qmp(id, "eject cdrom0", r.as_ref().map(|_| "{}".into()).map_err(|e| e.to_string()));
    r?;
    let mut iso = None;
    update_session(state, id, |s| iso = s.injected_iso.take())?;
    if let Some(p) = iso {
        tokio::task::spawn_blocking(move || remove_file_retry(&p)).await.ok();
    }
    Ok(())
}

// ------------------------------------------------------------------ démarrage / fermeture de Phénix

/// Au lancement : reprend le contrôle des VM restées actives, sinon les marque arrêtées.
pub async fn adopt_running(state: &Arc<AppState>) {
    let candidates: Vec<Session> = {
        let st = state.store.lock().unwrap();
        st.sessions.iter().filter(|s| s.status != SessionStatus::Stopped).cloned().collect()
    };
    for s in candidates {
        let connected = if s.qmp_port != 0 {
            QmpClient::connect(s.qmp_port, Duration::from_secs(2), event_handler(state, &s.id)).await.ok()
        } else {
            None
        };
        match connected {
            Some(qmp) => {
                // La pile filtrante a disparu avec l'ancien processus Phénix :
                // la carte est coupée par sécurité.
                let mut link_up = s.link_up;
                if s.network_mode == NetworkMode::InternetOnly && s.link_up {
                    let r = qmp.set_link(false).await;
                    state.log_qmp(&s.id, "set_link net0 up=false (reprise)", r.as_ref().map(|_| "{}".into()).map_err(|e| e.to_string()));
                    link_up = false;
                }
                let vm = Arc::new(RunningVm { qmp, net: None, pid: s.pid, adopted: true, kill_tx: Mutex::new(None), reboot: Default::default() });
                state.vms.lock().unwrap().insert(s.id.clone(), vm);
                let _ = update_session(state, &s.id, |x| x.link_up = link_up);
                state.log_qmp(&s.id, "reprise de contrôle", Ok("VM retrouvée après redémarrage de Phénix".into()));
            }
            None => {
                let mut iso = None;
                let _ = update_session(state, &s.id, |x| {
                    x.status = SessionStatus::Stopped;
                    x.pid = None;
                    iso = x.injected_iso.take();
                });
                if let Some(p) = iso {
                    remove_file_retry(&p);
                }
            }
        }
    }
}

/// À la fermeture : arrêt ACPI de toutes les VM si le paramètre est activé.
pub async fn shutdown_all(state: &Arc<AppState>) {
    if !state.store.lock().unwrap().settings.shutdown_on_exit {
        return;
    }
    let vms: Vec<Arc<RunningVm>> = state.vms.lock().unwrap().values().cloned().collect();
    for vm in vms {
        let _ = tokio::time::timeout(Duration::from_secs(2), vm.qmp.system_powerdown()).await;
    }
}
