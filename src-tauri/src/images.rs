//! Préparation des images mères (lecture seule après préparation) :
//! - Linux : image cloud officielle téléchargée, somme vérifiée, seed cloud-init,
//!   premier démarrage hors ligne puis scellement.
//! - Windows : ISO officielle (téléchargée depuis une URL Microsoft ou fournie),
//!   installation sans intervention via `autounattend.xml`, hors ligne.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use futures_util::StreamExt;
use serde::Deserialize;
use sha2::{Digest, Sha256, Sha512};
use tauri::Emitter;
use tokio::io::AsyncWriteExt;

use crate::bail;
use crate::error::{AppError, AppResult};
use crate::host::{self};
use crate::iso::{self, IsoEntry, IsoSource};
use crate::models::{BaseStatus, PrepProgress, Settings};
use crate::state::AppState;
use crate::vm::{cpu_model, run_tool};

struct LinuxSource {
    url: &'static str,
    sums_url: &'static str,
    file: &'static str,
    sha512: bool,
}

fn linux_source(id: &str) -> Option<LinuxSource> {
    match id {
        "ubuntu-24.04" => Some(LinuxSource {
            url: "https://cloud-images.ubuntu.com/noble/current/noble-server-cloudimg-amd64.img",
            sums_url: "https://cloud-images.ubuntu.com/noble/current/SHA256SUMS",
            file: "noble-server-cloudimg-amd64.img",
            sha512: false,
        }),
        "debian-13" => Some(LinuxSource {
            url: "https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-amd64.qcow2",
            sums_url: "https://cloud.debian.org/images/cloud/trixie/latest/SHA512SUMS",
            file: "debian-13-genericcloud-amd64.qcow2",
            sha512: true,
        }),
        _ => None,
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct WindowsSource {
    /// ISO déjà présente sur le disque.
    pub iso_path: Option<String>,
    /// Lien direct officiel Microsoft vers l'ISO.
    pub iso_url: Option<String>,
    pub product_key: Option<String>,
}

/// Clés génériques publiques de Microsoft : sélectionnent l'édition sans l'activer.
fn generic_key(base_id: &str) -> Option<&'static str> {
    match base_id {
        "windows-pro" => Some("VK7JG-NPHTM-C97JM-9MPGT-3V66T"),
        "windows-home" => Some("YTMG3-N6DKC-DKB77-7M9GH-8HVX7"),
        _ => None,
    }
}

const EVAL_PAGE: &str = "https://www.microsoft.com/en-us/evalcenter/download-windows-11-enterprise";

/// Extrait de la page publique du centre d'évaluation le lien de l'ISO 64 bits
/// dans la langue demandée (libellé « … ISO 64 bits (fr-FR) »).
pub fn find_eval_link(page: &str, locale: &str) -> Option<String> {
    let anchor = regex::Regex::new(r#"(?is)<a\b[^>]*>"#).ok()?;
    let href = regex::Regex::new(r#"(?i)href="(https://go\.microsoft\.com/fwlink/[^"]+)""#).ok()?;
    let label = regex::Regex::new(r#"(?i)aria-label="([^"]*)""#).ok()?;
    let wanted = format!("({})", locale.to_lowercase());
    for a in anchor.find_iter(page) {
        let tag = a.as_str();
        let (Some(h), Some(l)) = (href.captures(tag), label.captures(tag)) else { continue };
        let l = l[1].to_lowercase();
        if l.contains("iso") && l.contains("64") && l.contains(&wanted) {
            return Some(h[1].replace("&amp;", "&").replace("&#61;", "="));
        }
    }
    None
}

async fn resolve_eval_url(locale: &str) -> AppResult<String> {
    let page = http()?.get(EVAL_PAGE).send().await?.error_for_status()?.text().await?;
    find_eval_link(&page, locale).ok_or_else(|| {
        AppError::msg(format!(
            "Microsoft ne propose pas l'ISO d'évaluation en « {locale} » : changez la langue Windows dans les paramètres, ou choisissez une ISO"
        ))
    })
}

// ------------------------------------------------------------------ progression

struct Job {
    state: Arc<AppState>,
    base_id: String,
    cancel: Arc<AtomicBool>,
}

impl Job {
    fn progress(&self, stage: &str, progress: f64, message: impl Into<String>) {
        let _ = self.state.app.emit(
            "prep-progress",
            PrepProgress { base_id: self.base_id.clone(), stage: stage.into(), progress, message: message.into() },
        );
    }
    /// Capture de l'écran de la VM de préparation (affichée dans la carte de l'image).
    fn screen(&self, image: String) {
        let _ = self.state.app.emit("prep-screen", serde_json::json!({ "base_id": self.base_id, "image": image }));
    }
    fn check_cancel(&self) -> AppResult<()> {
        if self.cancel.load(Ordering::Relaxed) {
            bail!("Préparation annulée");
        }
        Ok(())
    }
    fn set_status(&self, status: BaseStatus, message: &str) {
        {
            let mut st = self.state.store.lock().unwrap();
            let file = st.base(&self.base_id).map(|b| b.file.clone()).unwrap_or_default();
            let st_paths_base = st.paths.base_file(&file);
            if let Some(b) = st.base_mut(&self.base_id) {
                b.status = status;
                b.message = message.into();
                if status == BaseStatus::Ready {
                    b.path = Some(st_paths_base.display().to_string());
                    b.prepared_at = Some(Utc::now());
                    b.expires_at = if self.base_id == "windows-eval" {
                        Some(Utc::now() + chrono::Duration::days(90))
                    } else {
                        None
                    };
                }
            }
            st.refresh_disk_sizes();
            let _ = st.save_bases();
        }
        self.state.emit_bases();
    }
}

enum Hasher {
    S256(Sha256),
    S512(Sha512),
}

impl Hasher {
    fn update(&mut self, d: &[u8]) {
        match self {
            Hasher::S256(h) => h.update(d),
            Hasher::S512(h) => h.update(d),
        }
    }
    fn finish(self) -> String {
        match self {
            Hasher::S256(h) => hex::encode(h.finalize()),
            Hasher::S512(h) => hex::encode(h.finalize()),
        }
    }
}

fn http() -> AppResult<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent("Phenix/0.1 (gestionnaire de VM)")
        .connect_timeout(Duration::from_secs(20))
        .build()?)
}

/// Télécharge `url` vers `dest` en calculant la somme ; renvoie la somme hexadécimale.
async fn download(job: &Job, url: &str, dest: &Path, sha512: bool) -> AppResult<String> {
    let part = dest.with_extension("part");
    let resp = http()?.get(url).send().await?.error_for_status()?;
    let total = resp.content_length();
    let mut file = tokio::fs::File::create(&part).await?;
    let mut hasher = if sha512 { Hasher::S512(Sha512::new()) } else { Hasher::S256(Sha256::new()) };
    let mut done: u64 = 0;
    let mut last = std::time::Instant::now();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        if job.cancel.load(Ordering::Relaxed) {
            drop(file);
            let _ = tokio::fs::remove_file(&part).await;
            bail!("Préparation annulée");
        }
        let chunk = chunk?;
        hasher.update(&chunk);
        file.write_all(&chunk).await?;
        done += chunk.len() as u64;
        if last.elapsed() > Duration::from_millis(300) {
            last = std::time::Instant::now();
            let p = total.map(|t| done as f64 / t as f64).unwrap_or(-1.0);
            let msg = match total {
                Some(t) => format!("{:.0} / {:.0} Mo", done as f64 / 1e6, t as f64 / 1e6),
                None => format!("{:.0} Mo", done as f64 / 1e6),
            };
            job.progress("download", p, msg);
        }
    }
    file.flush().await?;
    drop(file);
    tokio::fs::rename(&part, dest).await?;
    Ok(hasher.finish())
}

fn qemu_bins(state: &AppState) -> AppResult<(PathBuf, PathBuf)> {
    let h = state.host.read().unwrap();
    let q = h.qemu_path.clone().ok_or_else(|| AppError::msg("qemu-system-x86_64 introuvable"))?;
    let i = h.qemu_img_path.clone().ok_or_else(|| AppError::msg("qemu-img introuvable"))?;
    Ok((PathBuf::from(q), PathBuf::from(i)))
}

/// Configuration cloud-init du premier démarrage (création du compte, agrandissement
/// du disque, puis extinction). Écrite ligne par ligne : l'indentation YAML compte.
fn linux_user_data(user: &str, password: &str) -> String {
    [
        "#cloud-config".to_string(),
        "hostname: phenix-linux".into(),
        "users:".into(),
        format!("  - name: {user}"),
        "    gecos: Phenix".into(),
        "    groups: [sudo]".into(),
        "    shell: /bin/bash".into(),
        "    sudo: \"ALL=(ALL) NOPASSWD:ALL\"".into(),
        "    lock_passwd: false".into(),
        format!("    plain_text_passwd: {}", yaml_quote(password)),
        "ssh_pwauth: false".into(),
        "chpasswd:".into(),
        "  expire: false".into(),
        "growpart:".into(),
        "  mode: auto".into(),
        "  devices: ['/']".into(),
        "runcmd:".into(),
        "  - [sh, -c, \"touch /etc/cloud/cloud-init.disabled\"]".into(),
        "power_state:".into(),
        "  mode: poweroff".into(),
        "  delay: now".into(),
        "  timeout: 60".into(),
        "  condition: true".into(),
    ]
    .join("\n")
        + "\n"
}

/// Lance une VM de préparation et attend qu'elle s'éteigne d'elle-même.
/// Chaque redémarrage de l'invité arrête QEMU (voir `host::accel_args`) : on le relance
/// sur le même disque jusqu'à une vraie extinction.
async fn run_until_poweroff(job: &Job, qemu: &Path, args: Vec<String>, timeout: Duration, stage: &str, msg: &str) -> AppResult<()> {
    let started = std::time::Instant::now();
    let mut boots = 0u32;
    loop {
        let rebooted = run_once(job, qemu, &args, started, timeout, stage, msg, boots).await?;
        if !rebooted {
            return Ok(());
        }
        boots += 1;
        if boots > 20 {
            bail!("La VM redémarre en boucle ({boots} redémarrages) : préparation interrompue");
        }
    }
}

async fn capture_screen(qmp: &crate::qmp::QmpClient, file: &Path) -> AppResult<String> {
    let target = crate::host::ascii_path(&file.display().to_string());
    qmp.execute("screendump", serde_json::json!({ "filename": target })).await?;
    let path = file.to_path_buf();
    tokio::task::spawn_blocking(move || ppm_to_png_data_url(&std::fs::read(path)?))
        .await
        .map_err(|e| AppError::msg(e.to_string()))?
}

/// Image PPM (P6) de `screendump` → PNG réduit de moitié, en URL `data:`.
fn ppm_to_png_data_url(data: &[u8]) -> AppResult<String> {
    use base64::Engine;
    let mut fields: Vec<usize> = Vec::new();
    let mut i = 0usize;
    let mut magic = String::new();
    while fields.len() < 3 {
        while i < data.len() && (data[i].is_ascii_whitespace() || data[i] == b'#') {
            if data[i] == b'#' {
                while i < data.len() && data[i] != b'\n' {
                    i += 1;
                }
            } else {
                i += 1;
            }
        }
        let start = i;
        while i < data.len() && !data[i].is_ascii_whitespace() {
            i += 1;
        }
        let tok = std::str::from_utf8(&data[start..i]).map_err(|_| AppError::msg("PPM invalide"))?;
        if magic.is_empty() {
            magic = tok.to_string();
            if magic != "P6" {
                bail!("Format de capture inattendu");
            }
        } else {
            fields.push(tok.parse().map_err(|_| AppError::msg("PPM invalide"))?);
        }
    }
    i += 1; // un blanc après la valeur max
    let (w, h) = (fields[0], fields[1]);
    let pixels = data.get(i..i + w * h * 3).ok_or_else(|| AppError::msg("PPM tronqué"))?;
    let (ow, oh) = ((w / 2).max(1), (h / 2).max(1));
    let mut out = vec![0u8; ow * oh * 3];
    for y in 0..oh {
        for x in 0..ow {
            for c in 0..3 {
                let mut sum = 0u32;
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (sx, sy) = ((2 * x + dx).min(w - 1), (2 * y + dy).min(h - 1));
                    sum += pixels[(sy * w + sx) * 3 + c] as u32;
                }
                out[(y * ow + x) * 3 + c] = (sum / 4) as u8;
            }
        }
    }
    let mut png_bytes = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut png_bytes, ow as u32, oh as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().map_err(|e| AppError::msg(e.to_string()))?;
        writer.write_image_data(&out).map_err(|e| AppError::msg(e.to_string()))?;
    }
    Ok(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png_bytes)))
}

/// Un démarrage de la VM de préparation. Renvoie `true` si l'invité a redémarré.
#[allow(clippy::too_many_arguments)]
async fn run_once(
    job: &Job,
    qemu: &Path,
    args: &[String],
    started: std::time::Instant,
    timeout: Duration,
    stage: &str,
    msg: &str,
    boots: u32,
) -> AppResult<bool> {
    let qmp_port = crate::vm::free_port()?;
    let mut args = args.to_vec();
    args.extend(["-qmp".into(), format!("tcp:127.0.0.1:{qmp_port},server,wait=off")]);
    // Écran interactif dans l'onglet Consoles : VNC local, mot de passe aléatoire.
    let (vnc_display, ws_port) = crate::vm::vnc_ports()?;
    let vnc_password = crate::vm::random_password();
    args.extend(["-vnc".into(), format!("127.0.0.1:{vnc_display},websocket=127.0.0.1:{ws_port},password=on")]);
    let mut child = crate::host::qemu_command(qemu)
        .args(crate::host::qemu_args(&args))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| AppError::msg(format!("Lancement de QEMU impossible : {e}")))?;
    // Écoute des événements : un SHUTDOWN « reset » signale un redémarrage de l'invité.
    let reboot = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = reboot.clone();
    let handler: crate::qmp::EventHandler = Arc::new(move |ev| {
        if let crate::qmp::QmpEvent::Event(name, data) = ev {
            if name == "SHUTDOWN" && crate::vm::is_reboot(&data) {
                flag.store(true, Ordering::SeqCst);
            }
        }
    });
    let qmp = crate::qmp::QmpClient::connect(qmp_port, Duration::from_secs(20), handler).await.ok();
    if let Some(q) = &qmp {
        if q.set_vnc_password(&vnc_password).await.is_ok() {
            job.state
                .prep_consoles
                .lock()
                .unwrap()
                .insert(job.base_id.clone(), crate::models::ConsoleInfo { ws_port, password: vnc_password.clone() });
        }
    }
    let suffix = if boots > 0 { format!(" · redémarrage {boots}") } else { String::new() };
    let shot = std::env::temp_dir().join(format!("phenix-screen-{}.ppm", job.base_id));
    let mut tick = 0u64;
    let mut failures = 0u32;
    loop {
        job.progress(stage, -1.0, format!("{msg} · {} min{suffix}", started.elapsed().as_secs() / 60));
        // Toutes les ~4 s : capture d'écran, qui sert aussi de test de vie. Un QEMU
        // figé (il arrive que sa boucle principale se bloque) ne répond plus : on le relance.
        if let Some(q) = qmp.as_ref().filter(|_| tick % 2 == 1) {
            match capture_screen(q, &shot).await {
                Ok(img) => {
                    failures = 0;
                    job.screen(img);
                }
                Err(_) if child.try_wait().ok().flatten().is_none() => failures += 1,
                Err(_) => {}
            }
            if failures >= 6 {
                let _ = child.kill().await;
                let _ = std::fs::remove_file(&shot);
                return Ok(true);
            }
        }
        tick += 1;
        match tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
            Ok(Ok(status)) => {
                if status.success() {
                    return Ok(reboot.load(Ordering::SeqCst));
                }
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    use tokio::io::AsyncReadExt;
                    let _ = e.read_to_string(&mut err).await;
                }
                bail!("QEMU s'est arrêté en erreur : {}", err.trim());
            }
            Ok(Err(e)) => return Err(e.into()),
            Err(_) => {}
        }
        if job.cancel.load(Ordering::Relaxed) {
            let _ = child.kill().await;
            bail!("Préparation annulée");
        }
        if started.elapsed() > timeout {
            let _ = child.kill().await;
            bail!("Délai dépassé ({} min) : la VM ne s'est pas éteinte seule", timeout.as_secs() / 60);
        }
    }
}

fn seal(path: &Path) {
    if let Ok(meta) = std::fs::metadata(path) {
        let mut perm = meta.permissions();
        perm.set_readonly(true);
        let _ = std::fs::set_permissions(path, perm);
    }
}

fn unseal(path: &Path) {
    if let Ok(meta) = std::fs::metadata(path) {
        let mut perm = meta.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        let _ = std::fs::set_permissions(path, perm);
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

fn yaml_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

// ------------------------------------------------------------------ lancement des tâches

fn begin(state: &Arc<AppState>, base_id: &str) -> AppResult<Job> {
    {
        let st = state.store.lock().unwrap();
        let b = st.base(base_id).ok_or_else(|| AppError::msg("Image inconnue"))?;
        if b.status == BaseStatus::Preparing {
            bail!("Une préparation de cette image est déjà en cours");
        }
        let used = st.sessions.iter().filter(|s| s.base_image == base_id).count();
        if used > 0 {
            bail!(
                "{used} session(s) utilisent cette image : reconstruire l'image mère corromprait leurs clones. Supprimez-les d'abord."
            );
        }
    }
    let state_ok = state.host.read().unwrap().qemu_img_path.is_some();
    if !state_ok {
        bail!("QEMU n'est pas installé : impossible de préparer une image");
    }
    let cancel = Arc::new(AtomicBool::new(false));
    state.prep.lock().unwrap().insert(base_id.to_string(), cancel.clone());
    let job = Job { state: state.clone(), base_id: base_id.to_string(), cancel };
    job.set_status(BaseStatus::Preparing, "Préparation en cours");
    Ok(job)
}

fn finish(job: Job, result: AppResult<()>, tmp_files: &[PathBuf]) {
    for f in tmp_files {
        let _ = std::fs::remove_file(f);
    }
    job.state.prep.lock().unwrap().remove(&job.base_id);
    job.state.prep_consoles.lock().unwrap().remove(&job.base_id);
    match result {
        Ok(()) => {
            job.progress("done", 1.0, "Image prête");
            job.set_status(BaseStatus::Ready, "Prête");
        }
        Err(e) => {
            job.progress("error", 0.0, e.to_string());
            job.set_status(BaseStatus::Failed, &e.to_string());
        }
    }
}

pub fn cancel(state: &AppState, base_id: &str) {
    if let Some(flag) = state.prep.lock().unwrap().get(base_id) {
        flag.store(true, Ordering::Relaxed);
    }
}

pub fn delete_base(state: &Arc<AppState>, base_id: &str) -> AppResult<()> {
    let path = {
        let st = state.store.lock().unwrap();
        let b = st.base(base_id).ok_or_else(|| AppError::msg("Image inconnue"))?;
        if b.status == BaseStatus::Preparing {
            bail!("Annulez d'abord la préparation en cours");
        }
        if st.sessions.iter().any(|s| s.base_image == base_id) {
            bail!("Des sessions utilisent encore cette image");
        }
        st.base_path(b)
    };
    if path.exists() {
        unseal(&path);
        std::fs::remove_file(&path)?;
    }
    {
        let mut st = state.store.lock().unwrap();
        if let Some(b) = st.base_mut(base_id) {
            b.status = BaseStatus::Missing;
            b.size_bytes = 0;
            b.prepared_at = None;
            b.expires_at = None;
            b.message = String::new();
        }
        st.save_bases()?;
    }
    state.emit_bases();
    Ok(())
}

// ------------------------------------------------------------------ Linux

pub fn prepare_linux(state: &Arc<AppState>, base_id: &str) -> AppResult<()> {
    let src = linux_source(base_id).ok_or_else(|| AppError::msg("Distribution inconnue"))?;
    let job = begin(state, base_id)?;
    tokio::spawn(async move {
        let mut tmp = Vec::new();
        let r = linux_job(&job, &src, &mut tmp).await;
        finish(job, r, &tmp);
    });
    Ok(())
}

async fn linux_job(job: &Job, src: &LinuxSource, tmp: &mut Vec<PathBuf>) -> AppResult<()> {
    let state = job.state.clone();
    let (qemu, qemu_img) = qemu_bins(&state)?;
    let (paths, settings, base_file) = {
        let st = state.store.lock().unwrap();
        let b = st.base(&job.base_id).unwrap();
        (st.paths.clone(), st.settings.clone(), st.paths.base_file(&b.file))
    };
    let old_file = {
        let st = state.store.lock().unwrap();
        st.base(&job.base_id).map(|b| st.base_path(b))
    };
    let host_info = state.host.read().unwrap().clone();

    job.progress("checksum", -1.0, "Récupération des sommes de contrôle officielles");
    let sums = http()?.get(src.sums_url).send().await?.error_for_status()?.text().await?;
    let expected = sums
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let h = it.next()?;
            let f = it.next()?.trim_start_matches('*');
            (f == src.file).then(|| h.to_lowercase())
        })
        .next()
        .ok_or_else(|| AppError::msg("Somme de contrôle introuvable pour cette image"))?;

    let dl = paths.downloads_dir.join(src.file);
    tmp.push(dl.clone());
    tmp.push(dl.with_extension("part"));
    job.progress("download", 0.0, "Téléchargement de l'image officielle");
    let got = download(job, src.url, &dl, src.sha512).await?;
    if got != expected {
        bail!("Somme de contrôle invalide : fichier corrompu ou altéré (attendu {expected}, obtenu {got})");
    }
    job.check_cancel()?;

    let work = base_file.with_extension("qcow2.tmp");
    tmp.push(work.clone());
    job.progress("convert", -1.0, "Conversion en qcow2");
    run_tool(&qemu_img, &["convert".into(), "-O".into(), "qcow2".into(), dl.display().to_string(), work.display().to_string()]).await?;
    run_tool(&qemu_img, &["resize".into(), work.display().to_string(), "32G".into()]).await?;
    job.check_cancel()?;

    job.progress("cloud-init", -1.0, "Création du seed cloud-init");
    let seed = paths.tmp_dir.join(format!("seed-{}.iso", job.base_id));
    tmp.push(seed.clone());
    let user_data = linux_user_data(&settings.guest_user, &settings.guest_password);
    let meta_data = format!("instance-id: phenix-{}\nlocal-hostname: phenix-linux\n", job.base_id);
    let seed_out = seed.clone();
    tokio::task::spawn_blocking(move || {
        iso::build_iso(
            &seed_out,
            "CIDATA",
            &[
                IsoEntry { name: "user-data".into(), source: IsoSource::Bytes(user_data.into_bytes()) },
                IsoEntry { name: "meta-data".into(), source: IsoSource::Bytes(meta_data.into_bytes()) },
            ],
        )
    })
    .await
    .map_err(|e| AppError::msg(e.to_string()))??;

    let mut args: Vec<String> = vec!["-nodefaults".into(), "-machine".into(), "q35".into()];
    args.extend(host::accel_args(&host_info.accel));
    args.extend([
        "-m".into(),
        "2048".into(),
        "-smp".into(),
        "2".into(),
        "-cpu".into(),
        cpu_model(&settings, &host_info),
        "-drive".into(),
        format!("file={},if=virtio,format=qcow2", work.display()),
        "-drive".into(),
        format!("file={},if=none,id=seed,media=cdrom,readonly=on,format=raw", seed.display()),
        "-device".into(),
        "ide-cd,drive=seed,bus=ide.1".into(),
        // Carte réseau sans aucune sortie (slirp `restrict=on` bloque tout) : Debian/Ubuntu
        // obtiennent une adresse tout de suite au lieu d'attendre le réseau 2 minutes.
        "-nic".into(),
        "user,restrict=on,model=virtio-net-pci".into(),
        "-vga".into(),
        "std".into(),
        "-display".into(),
        "none".into(),
    ]);
    run_until_poweroff(job, &qemu, args, Duration::from_secs(20 * 60), "firstboot", "Premier démarrage hors ligne (cloud-init)").await?;

    job.progress("seal", -1.0, "Scellement de l'image mère");
    for f in [Some(base_file.clone()), old_file.clone()].into_iter().flatten() {
        if f.exists() {
            unseal(&f);
            std::fs::remove_file(&f)?;
        }
    }
    std::fs::rename(&work, &base_file)?;
    seal(&base_file);
    Ok(())
}

// ------------------------------------------------------------------ Windows

pub fn prepare_windows(state: &Arc<AppState>, base_id: &str, source: WindowsSource) -> AppResult<()> {
    if !base_id.starts_with("windows-") {
        bail!("Image Windows inconnue");
    }
    let has_path = source.iso_path.as_deref().map(|p| !p.trim().is_empty()).unwrap_or(false);
    let has_url = source.iso_url.as_deref().map(|u| !u.trim().is_empty()).unwrap_or(false);
    if !has_path && !has_url && base_id != "windows-eval" {
        bail!("Indiquez une ISO Windows (fichier ou lien de téléchargement officiel)");
    }
    if has_url {
        let url = source.iso_url.as_deref().unwrap().trim();
        let ok = reqwest::Url::parse(url).map(|u| u.scheme() == "https").unwrap_or(false);
        if !ok {
            bail!("Le lien de téléchargement doit être une URL https");
        }
    }
    let job = begin(state, base_id)?;
    tokio::spawn(async move {
        let mut tmp = Vec::new();
        let r = windows_job(&job, source, &mut tmp).await;
        finish(job, r, &tmp);
    });
    Ok(())
}

pub fn autounattend_xml(settings: &Settings, product_key: Option<&str>) -> String {
    let user = xml_escape(&settings.guest_user);
    let pw = xml_escape(&settings.guest_password);
    let lang = xml_escape(&settings.windows_locale);
    let input = xml_escape(&settings.windows_input_locale);
    let tz = xml_escape(&settings.windows_timezone);
    let comp = |name: &str| {
        format!(
            r#"<component name="{name}" processorArchitecture="amd64" publicKeyToken="31bf3856ad364e35" language="neutral" versionScope="nonSxS" xmlns:wcm="http://schemas.microsoft.com/WMIConfig/2002/State" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">"#
        )
    };
    let key_xml = product_key
        .map(|k| format!("<ProductKey><Key>{}</Key><WillShowUI>OnError</WillShowUI></ProductKey>", xml_escape(k)))
        .unwrap_or_default();
    let bypass = ["BypassTPMCheck", "BypassSecureBootCheck", "BypassRAMCheck", "BypassCPUCheck", "BypassStorageCheck"]
        .iter()
        .enumerate()
        .map(|(i, v)| {
            format!(
                r#"<RunSynchronousCommand wcm:action="add"><Order>{}</Order><Path>reg add HKLM\SYSTEM\Setup\LabConfig /v {v} /t REG_DWORD /d 1 /f</Path></RunSynchronousCommand>"#,
                i + 1
            )
        })
        .collect::<String>();
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<unattend xmlns="urn:schemas-microsoft-com:unattend" xmlns:wcm="http://schemas.microsoft.com/WMIConfig/2002/State">
  <settings pass="windowsPE">
    {intl_pe}
      <SetupUILanguage><UILanguage>{lang}</UILanguage></SetupUILanguage>
      <InputLocale>{input}</InputLocale>
      <SystemLocale>{lang}</SystemLocale>
      <UILanguage>{lang}</UILanguage>
      <UserLocale>{lang}</UserLocale>
    </component>
    {setup}
      <RunSynchronous>{bypass}</RunSynchronous>
      <DiskConfiguration>
        <Disk wcm:action="add">
          <DiskID>0</DiskID>
          <WillWipeDisk>true</WillWipeDisk>
          <CreatePartitions>
            <CreatePartition wcm:action="add"><Order>1</Order><Type>Primary</Type><Extend>true</Extend></CreatePartition>
          </CreatePartitions>
          <ModifyPartitions>
            <ModifyPartition wcm:action="add"><Order>1</Order><PartitionID>1</PartitionID><Format>NTFS</Format><Label>Windows</Label><Letter>C</Letter><Active>true</Active></ModifyPartition>
          </ModifyPartitions>
        </Disk>
      </DiskConfiguration>
      <ImageInstall>
        <OSImage>
          <InstallTo><DiskID>0</DiskID><PartitionID>1</PartitionID></InstallTo>
          <WillShowUI>OnError</WillShowUI>
        </OSImage>
      </ImageInstall>
      <UserData>
        <AcceptEula>true</AcceptEula>
        {key_xml}
      </UserData>
    </component>
  </settings>
  <settings pass="specialize">
    {shell_spec}
      <ComputerName>PHENIX-WIN</ComputerName>
      <TimeZone>{tz}</TimeZone>
    </component>
  </settings>
  <settings pass="oobeSystem">
    {intl}
      <InputLocale>{input}</InputLocale>
      <SystemLocale>{lang}</SystemLocale>
      <UILanguage>{lang}</UILanguage>
      <UserLocale>{lang}</UserLocale>
    </component>
    {shell}
      <OOBE>
        <HideEULAPage>true</HideEULAPage>
        <HideOEMRegistrationScreen>true</HideOEMRegistrationScreen>
        <HideOnlineAccountScreens>true</HideOnlineAccountScreens>
        <HideWirelessSetupInOOBE>true</HideWirelessSetupInOOBE>
        <ProtectYourPC>3</ProtectYourPC>
      </OOBE>
      <UserAccounts>
        <LocalAccounts>
          <LocalAccount wcm:action="add">
            <Name>{user}</Name>
            <Group>Administrators</Group>
            <Password><Value>{pw}</Value><PlainText>true</PlainText></Password>
          </LocalAccount>
        </LocalAccounts>
      </UserAccounts>
      <AutoLogon>
        <Enabled>true</Enabled>
        <Username>{user}</Username>
        <Password><Value>{pw}</Value><PlainText>true</PlainText></Password>
        <LogonCount>1</LogonCount>
      </AutoLogon>
      <FirstLogonCommands>
        <SynchronousCommand wcm:action="add"><Order>1</Order><CommandLine>reg add "HKLM\SOFTWARE\Policies\Microsoft\Windows\DataCollection" /v AllowTelemetry /t REG_DWORD /d 0 /f</CommandLine></SynchronousCommand>
        <SynchronousCommand wcm:action="add"><Order>2</Order><CommandLine>reg add "HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon" /v AutoAdminLogon /t REG_SZ /d 1 /f</CommandLine></SynchronousCommand>
        <SynchronousCommand wcm:action="add"><Order>3</Order><CommandLine>shutdown /s /t 30 /f</CommandLine></SynchronousCommand>
      </FirstLogonCommands>
    </component>
  </settings>
</unattend>
"#,
        intl_pe = comp("Microsoft-Windows-International-Core-WinPE"),
        setup = comp("Microsoft-Windows-Setup"),
        shell_spec = comp("Microsoft-Windows-Shell-Setup"),
        intl = comp("Microsoft-Windows-International-Core"),
        shell = comp("Microsoft-Windows-Shell-Setup"),
    )
}

async fn windows_job(job: &Job, source: WindowsSource, tmp: &mut Vec<PathBuf>) -> AppResult<()> {
    let state = job.state.clone();
    let (qemu, qemu_img) = qemu_bins(&state)?;
    let (paths, settings, base_file) = {
        let st = state.store.lock().unwrap();
        let b = st.base(&job.base_id).unwrap();
        (st.paths.clone(), st.settings.clone(), st.paths.base_file(&b.file))
    };
    let old_file = {
        let st = state.store.lock().unwrap();
        st.base(&job.base_id).map(|b| st.base_path(b))
    };
    let host_info = state.host.read().unwrap().clone();

    // 1. ISO
    let iso_path = match source.iso_path.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => {
            let p = PathBuf::from(p);
            if !p.is_file() {
                bail!("ISO introuvable : {}", p.display());
            }
            p
        }
        None => {
            let dest = paths.downloads_dir.join(format!("{}-{}.iso", job.base_id, settings.windows_locale));
            if dest.is_file() {
                job.progress("download", 1.0, "ISO déjà téléchargée : réutilisée");
            } else {
                let url = match source.iso_url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
                    Some(u) => u.to_string(),
                    None => {
                        job.progress("download", -1.0, "Recherche de l'ISO officielle sur le centre d'évaluation Microsoft");
                        resolve_eval_url(&settings.windows_locale).await?
                    }
                };
                tmp.push(dest.with_extension("part"));
                job.progress("download", 0.0, "Téléchargement de l'ISO depuis Microsoft");
                let sum = download(job, &url, &dest, false).await?;
                job.progress("download", 1.0, format!("ISO téléchargée · SHA-256 {}…", &sum[..16]));
            }
            dest
        }
    };
    job.check_cancel()?;

    // 2. Disque vierge
    let work = base_file.with_extension("qcow2.tmp");
    tmp.push(work.clone());
    job.progress("disk", -1.0, "Création du disque 64 Go");
    run_tool(&qemu_img, &["create".into(), "-f".into(), "qcow2".into(), work.display().to_string(), "64G".into()]).await?;

    // 3. Fichier de réponses
    let key = source
        .product_key
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(str::to_string)
        .or_else(|| generic_key(&job.base_id).map(str::to_string));
    let xml = autounattend_xml(&settings, key.as_deref());
    let unattend = paths.tmp_dir.join(format!("unattend-{}.iso", job.base_id));
    tmp.push(unattend.clone());
    let out = unattend.clone();
    tokio::task::spawn_blocking(move || {
        iso::build_iso(&out, "UNATTEND", &[IsoEntry { name: "autounattend.xml".into(), source: IsoSource::Bytes(xml.into_bytes()) }])
    })
    .await
    .map_err(|e| AppError::msg(e.to_string()))??;

    // 4. Installation hors ligne, fenêtre visible pour suivre l'avancement.
    let threads = host_info.cpu_threads.max(1);
    let mut args: Vec<String> = vec!["-nodefaults".into(), "-machine".into(), "q35".into()];
    args.extend(host::accel_args(&host_info.accel));
    args.extend([
        "-name".into(),
        format!("guest=Installation {}", job.base_id),
        "-m".into(),
        "4096".into(),
        "-smp".into(),
        threads.min(4).to_string(),
        "-cpu".into(),
        cpu_model(&settings, &host_info),
        "-drive".into(),
        format!("file={},if=none,id=hd0,format=qcow2", work.display()),
        "-device".into(),
        "ide-hd,drive=hd0,bus=ide.0,bootindex=1".into(),
        "-drive".into(),
        format!("file={},if=none,id=win,media=cdrom,readonly=on,format=raw", iso_path.display()),
        "-device".into(),
        "ide-cd,drive=win,bus=ide.1,bootindex=0".into(),
        "-drive".into(),
        format!("file={},if=none,id=ans,media=cdrom,readonly=on,format=raw", unattend.display()),
        "-device".into(),
        "ide-cd,drive=ans,bus=ide.2".into(),
        "-nic".into(),
        "none".into(),
        "-device".into(),
        "qemu-xhci".into(),
        "-device".into(),
        "usb-tablet".into(),
        "-vga".into(),
        "std".into(),
        "-rtc".into(),
        "base=localtime".into(),
    ]);
    // Pas de fenêtre QEMU : l'écran s'affiche dans la carte de l'image (captures).
    args.extend(["-display".into(), "none".into()]);
    run_until_poweroff(job, &qemu, args, Duration::from_secs(4 * 3600), "install", "Installation Windows sans intervention")
    .await?;

    let size = std::fs::metadata(&work).map(|m| m.len()).unwrap_or(0);
    if size < 4_000_000_000 {
        bail!("Installation incomplète : le disque ne fait que {:.1} Go", size as f64 / 1e9);
    }

    job.progress("seal", -1.0, "Scellement de l'image mère");
    for f in [Some(base_file.clone()), old_file.clone()].into_iter().flatten() {
        if f.exists() {
            unseal(&f);
            std::fs::remove_file(&f)?;
        }
    }
    std::fs::rename(&work, &base_file)?;
    seal(&base_file);
    // L'ISO téléchargée reste dans downloads/ pour une reconstruction rapide.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_eval_link_for_locale() {
        let page = r#"<a href="https://go.microsoft.com/fwlink/?LinkId=1&amp;culture=fr-fr" aria-label="ISO 64 bits (en-US)">x</a>
<a class="b" href="https://go.microsoft.com/fwlink/?LinkId=2&amp;culture=fr-fr" aria-label="Téléchargez Windows 11 Entreprise ISO 64 bits (fr-FR)">y</a>"#;
        assert_eq!(find_eval_link(page, "fr-FR").as_deref(), Some("https://go.microsoft.com/fwlink/?LinkId=2&culture=fr-fr"));
        assert_eq!(find_eval_link(page, "de-DE"), None);
    }

    #[test]
    fn unattend_contains_key_and_escapes() {
        let mut s = Settings::default();
        s.guest_password = "a<b&c".into();
        let x = autounattend_xml(&s, Some("VK7JG-NPHTM-C97JM-9MPGT-3V66T"));
        assert!(x.contains("<Key>VK7JG-NPHTM-C97JM-9MPGT-3V66T</Key>"));
        assert!(x.contains("a&lt;b&amp;c"));
        assert!(x.contains("BypassTPMCheck"));
        let none = autounattend_xml(&s, None);
        assert!(!none.contains("<ProductKey>"));
    }
}

#[cfg(test)]
mod user_data_tests {
    use super::*;

    #[test]
    fn cloud_init_keeps_yaml_indentation() {
        let u = linux_user_data("phenix", "s3cret");
        assert!(u.contains("\npower_state:\n  mode: poweroff\n"), "{u}");
        assert!(u.contains("\nusers:\n  - name: phenix\n    gecos: Phenix\n"), "{u}");
        assert!(u.contains("\ngrowpart:\n  mode: auto\n"), "{u}");
    }

    /// Écrit un seed CIDATA réel pour un test manuel : PHENIX_SEED_OUT=chemin.iso
    #[test]
    #[ignore]
    fn write_seed_for_manual_test() {
        let out = std::env::var("PHENIX_SEED_OUT").unwrap();
        iso::build_iso(
            std::path::Path::new(&out),
            "CIDATA",
            &[
                IsoEntry { name: "user-data".into(), source: IsoSource::Bytes(linux_user_data("phenix", "phenix").into_bytes()) },
                IsoEntry { name: "meta-data".into(), source: IsoSource::Bytes(b"instance-id: phenix-test\nlocal-hostname: phenix-linux\n".to_vec()) },
            ],
        )
        .unwrap();
    }
}

#[cfg(test)]
mod screen_tests {
    #[test]
    fn ppm_converts_to_png_data_url() {
        let mut ppm = b"P6\n4 2\n255\n".to_vec();
        ppm.extend(std::iter::repeat([10u8, 200, 30]).take(8).flatten());
        let url = super::ppm_to_png_data_url(&ppm).unwrap();
        assert!(url.starts_with("data:image/png;base64,iVBOR"), "{url}");
    }
}
