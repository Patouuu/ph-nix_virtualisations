//! Détection de l'hôte : binaires QEMU, accélération matérielle (KVM / WHPX), ressources.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use crate::models::{HostInfo, Settings};

#[cfg(windows)]
const EXE: &str = ".exe";
#[cfg(not(windows))]
const EXE: &str = "";

/// Crée une commande sans fenêtre console (Windows).
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c.stdin(Stdio::null());
    c
}

/// Commande `qemu-system-*` : QEMU calcule mal le dossier de ses firmwares quand
/// son propre chemin contient des accents (ex. « Phénix ») ; on le lance donc
/// depuis son dossier avec `-L share` (chemin relatif, sans accent).
pub fn qemu_command(bin: &Path) -> Command {
    let mut c = command(bin);
    if let Some(dir) = bin.parent() {
        c.current_dir(dir);
        if dir.join("share").is_dir() {
            c.args(["-L", "share"]);
        }
    }
    c
}

/// QEMU (Windows) lit sa ligne de commande dans la page de code ANSI puis la traite
/// comme de l'UTF-8 : tout chemin accentué devient introuvable. On remplace ces
/// chemins par leur nom court 8.3 (ASCII).
pub fn qemu_args<I, S>(args: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter().map(|a| qemu_arg(a.as_ref())).collect()
}

pub fn qemu_arg(arg: &str) -> String {
    if arg.is_ascii() {
        return arg.to_string();
    }
    // Les options QEMU ont la forme `cle=valeur,cle=valeur` ; un chemin peut aussi être seul.
    arg.split(',')
        .map(|part| match part.split_once('=') {
            Some((k, v)) if looks_like_path(v) => format!("{k}={}", ascii_path(v)),
            _ if looks_like_path(part) => ascii_path(part),
            _ => part.to_string(),
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn looks_like_path(s: &str) -> bool {
    let b = s.as_bytes();
    (b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')) || s.starts_with(r"\\")
}

/// Chemin équivalent sans accent (nom court 8.3) ; pour un fichier pas encore créé,
/// on raccourcit son dossier parent.
pub fn ascii_path(p: &str) -> String {
    if p.is_ascii() {
        return p.to_string();
    }
    let path = Path::new(p);
    if let Some(short) = short_name(path) {
        return short;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) if parent != path => {
            let parent = ascii_path(&parent.display().to_string());
            Path::new(&parent).join(name).display().to_string()
        }
        _ => p.to_string(),
    }
}

#[cfg(windows)]
fn short_name(path: &Path) -> Option<String> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
    if !path.exists() {
        return None;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut buf = vec![0u16; 1024];
    let n = unsafe { GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    let s = std::ffi::OsString::from_wide(&buf[..n]).to_string_lossy().to_string();
    s.is_ascii().then_some(s)
}

#[cfg(not(windows))]
fn short_name(_: &Path) -> Option<String> {
    None
}

/// Dossiers où Phénix range sa propre copie de QEMU : `<dossier de l'exe>/qemu`
/// une fois installé, `src-tauri/resources/qemu` en développement.
pub fn bundled_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(exe_dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        dirs.push(exe_dir.join("qemu"));
    }
    if cfg!(debug_assertions) {
        dirs.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("resources").join("qemu"));
    }
    dirs
}

fn candidate_dirs(settings: &Settings) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if !settings.qemu_dir.trim().is_empty() {
        dirs.push(PathBuf::from(settings.qemu_dir.trim()));
    }
    dirs.extend(bundled_dirs());
    if let Ok(d) = std::env::var("PHENIX_QEMU_DIR") {
        dirs.push(PathBuf::from(d));
    }
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    #[cfg(windows)]
    {
        dirs.push(PathBuf::from(r"C:\Program Files\qemu"));
        dirs.push(PathBuf::from(r"C:\Program Files (x86)\qemu"));
    }
    #[cfg(not(windows))]
    {
        dirs.push(PathBuf::from("/usr/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }
    dirs
}

pub fn find_binary(settings: &Settings, name: &str) -> Option<PathBuf> {
    let file = format!("{name}{EXE}");
    candidate_dirs(settings).into_iter().map(|d| d.join(&file)).find(|p| p.is_file())
}

async fn version_of(bin: &Path) -> Option<String> {
    let out = tokio::time::timeout(Duration::from_secs(10), command(bin).arg("--version").output())
        .await
        .ok()?
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // "QEMU emulator version 9.1.2 (...)" / "qemu-img version 9.1.2 ..."
    text.lines()
        .next()
        .and_then(|l| l.split("version").nth(1))
        .map(|v| v.trim().split_whitespace().next().unwrap_or("").to_string())
        .filter(|v| !v.is_empty())
}

/// Vérifie qu'un accélérateur démarre réellement (QEMU reste en vie 3 s avec `-S`).
async fn probe_accel(qemu: &Path, accel: &str) -> Result<(), String> {
    let mut child = qemu_command(qemu)
        .args(["-machine", "q35", "-accel", accel, "-display", "none", "-nodefaults", "-S", "-m", "64"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| e.to_string())?;
    match tokio::time::timeout(Duration::from_secs(3), child.wait()).await {
        Ok(_) => {
            let mut err = String::new();
            if let Some(mut s) = child.stderr.take() {
                use tokio::io::AsyncReadExt;
                let _ = s.read_to_string(&mut err).await;
            }
            Err(err.trim().lines().last().unwrap_or("échec du démarrage").to_string())
        }
        Err(_) => {
            let _ = child.kill().await;
            Ok(())
        }
    }
}

pub fn accel_args(accel: &str) -> Vec<String> {
    match accel {
        "kvm" => vec!["-accel".into(), "kvm".into()],
        // `kernel-irqchip=off` (contrôleur d'interruptions émulé par QEMU) bloque
        // le démarrage de Windows 11 sur le logo : on ne l'utilise qu'en secours.
        // Avec WHPX, QEMU plante quand l'invité redémarre (« Unexpected VP exit code 4 ») :
        // un redémarrage arrête QEMU, et Phénix relance aussitôt un processus neuf.
        "whpx" => vec!["-accel".into(), "whpx".into(), "-accel".into(), "tcg".into(), "-action".into(), "reboot=shutdown".into()],
        "whpx-compat" => vec!["-accel".into(), "whpx,kernel-irqchip=off".into(), "-accel".into(), "tcg".into()],
        _ => vec!["-accel".into(), "tcg,thread=multi".into()],
    }
}

pub async fn detect(settings: &Settings, data_dir: &Path) -> HostInfo {
    let mut info = HostInfo {
        os: std::env::consts::OS.to_string(),
        data_dir: data_dir.display().to_string(),
        accel: "tcg".into(),
        checked: true,
        ..Default::default()
    };

    let mut sys = sysinfo::System::new();
    sys.refresh_memory();
    info.total_ram_mb = sys.total_memory() / (1024 * 1024);
    info.cpu_threads = std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(1);

    let disks = sysinfo::Disks::new_with_refreshed_list();
    info.free_disk_bytes = disks
        .list()
        .iter()
        .filter(|d| data_dir.starts_with(d.mount_point()))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(|d| d.available_space());

    let qemu = find_binary(settings, "qemu-system-x86_64");
    let qemu_img = find_binary(settings, "qemu-img");
    if let Some(q) = &qemu {
        info.qemu_path = Some(q.display().to_string());
        info.qemu_bundled = bundled_dirs().iter().any(|d| q.starts_with(d));
        info.qemu_version = version_of(q).await;
    }
    if let Some(q) = &qemu_img {
        info.qemu_img_path = Some(q.display().to_string());
        info.qemu_img_version = version_of(q).await;
    }

    let Some(qemu) = qemu else {
        info.accel_detail = "QEMU introuvable".into();
        return info;
    };

    let wanted = if cfg!(windows) { "whpx" } else { "kvm" };
    if cfg!(target_os = "linux") {
        let kvm_ok = std::fs::OpenOptions::new().read(true).write(true).open("/dev/kvm").is_ok();
        if !kvm_ok {
            info.accel_detail = "/dev/kvm inaccessible (module KVM absent ou droits insuffisants) — repli TCG".into();
            return info;
        }
    }
    let mut probe = probe_accel(&qemu, wanted).await.map(|_| wanted);
    if wanted == "whpx" && probe.is_err() {
        probe = probe_accel(&qemu, "whpx,kernel-irqchip=off").await.map(|_| "whpx-compat");
    }
    match probe {
        Ok(chosen) => {
            info.accel = chosen.into();
            info.accel_detail = if wanted == "whpx" {
                "Windows Hypervisor Platform actif".into()
            } else {
                "/dev/kvm disponible".into()
            };
        }
        Err(e) => {
            info.accel_detail = format!("{} indisponible ({e}) — repli logiciel TCG", wanted.to_uppercase());
        }
    }
    info
}

// ------------------------------------------------------------------ disques & outillage

/// Disques de l'hôte avec leur espace libre (choix de l'emplacement des VM).
pub fn list_drives() -> Vec<crate::models::DriveInfo> {
    let system_root = std::env::var("SystemDrive").unwrap_or_else(|_| "/".into());
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let mut out: Vec<crate::models::DriveInfo> = disks
        .list()
        .iter()
        .filter(|d| d.total_space() > 1_000_000_000)
        .map(|d| {
            let mount = d.mount_point().display().to_string();
            let system = if cfg!(windows) {
                mount.to_uppercase().starts_with(&system_root.to_uppercase())
            } else {
                mount == "/"
            };
            crate::models::DriveInfo {
                name: d.name().to_string_lossy().to_string(),
                total_bytes: d.total_space(),
                free_bytes: d.available_space(),
                removable: d.is_removable(),
                system,
                mount,
            }
        })
        .collect();
    out.sort_by(|a, b| a.mount.cmp(&b.mount));
    out.dedup_by(|a, b| a.mount == b.mount);
    out
}

/// Espace libre du disque qui contient `path`.
pub fn free_space_for(path: &Path) -> Option<u64> {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    disks
        .list()
        .iter()
        .filter(|d| path.starts_with(d.mount_point()))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(|d| d.available_space())
}

/// Installe QEMU via winget (Windows). L'installeur officiel demande lui-même l'élévation.
pub async fn install_qemu() -> Result<String, String> {
    if !cfg!(windows) {
        return Err("Sous Linux, installez QEMU avec votre gestionnaire de paquets, par exemple : sudo apt install qemu-system-x86 qemu-utils".into());
    }
    let out = command("winget")
        .args([
            "install",
            "--id",
            "SoftwareFreedomConservancy.QEMU",
            "--exact",
            "--silent",
            "--accept-package-agreements",
            "--accept-source-agreements",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("winget introuvable ({e}) : installez QEMU depuis qemu.org"))?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    if out.status.success() || text.contains("already installed") || text.contains("déjà installé") {
        Ok("QEMU installé".into())
    } else {
        let last = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("échec");
        Err(format!("Installation de QEMU échouée : {}", last.trim()))
    }
}

/// Active la Plateforme de l'hyperviseur Windows (WHPX). Demande l'élévation (UAC).
pub async fn enable_whpx() -> Result<String, String> {
    if !cfg!(windows) {
        return Err("WHPX n'existe que sous Windows ; sous Linux, chargez le module KVM".into());
    }
    let inner = "Enable-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform -All -NoRestart | Out-Null";
    let script = format!(
        "$p = Start-Process powershell -Verb RunAs -Wait -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile','-Command','{inner}'; exit $p.ExitCode"
    );
    let out = command("powershell")
        .args(["-NoProfile", "-Command", &script])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok("Plateforme de l'hyperviseur activée : redémarrez le PC pour en profiter".into())
    } else {
        Err("Activation annulée ou refusée (droits administrateur nécessaires)".into())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn accented_paths_become_ascii() {
        let dir = std::env::temp_dir().join("phénix-test-accents");
        std::fs::create_dir_all(&dir).unwrap();
        let disk = dir.join("disk.qcow2");
        let arg = qemu_arg(&format!("file={},if=none,id=hd0", disk.display()));
        assert!(arg.is_ascii(), "{arg}");
        assert!(arg.ends_with("disk.qcow2,if=none,id=hd0"), "{arg}");
        assert_eq!(qemu_arg("-m"), "-m");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
