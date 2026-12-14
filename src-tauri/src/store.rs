//! Persistance JSON locale : sessions.json, settings.json, bases.json.
//! Écriture atomique (fichier temporaire puis renommage).

use std::fs;
use std::path::{Path, PathBuf};

use serde::{de::DeserializeOwned, Serialize};

use crate::error::AppResult;
use crate::models::{BaseImage, BaseStatus, OsKind, Session, Settings};

/// `root` : configuration (JSON). `storage` : données lourdes (images, ISO, disques),
/// éventuellement sur un autre disque.
#[derive(Debug, Clone)]
pub struct Paths {
    pub root: PathBuf,
    pub storage: PathBuf,
    pub sessions_dir: PathBuf,
    pub base_dir: PathBuf,
    pub downloads_dir: PathBuf,
    pub tmp_dir: PathBuf,
}

impl Paths {
    pub fn new(root: PathBuf, storage_dir: &str) -> AppResult<Self> {
        let storage = if storage_dir.trim().is_empty() { root.clone() } else { PathBuf::from(storage_dir.trim()) };
        let p = Self {
            sessions_dir: storage.join("sessions"),
            base_dir: storage.join("base"),
            downloads_dir: storage.join("downloads"),
            tmp_dir: storage.join("tmp"),
            storage,
            root,
        };
        for d in [&p.root, &p.storage, &p.sessions_dir, &p.base_dir, &p.downloads_dir, &p.tmp_dir] {
            fs::create_dir_all(d)?;
        }
        Ok(p)
    }
    pub fn sessions_json(&self) -> PathBuf {
        self.root.join("sessions.json")
    }
    pub fn settings_json(&self) -> PathBuf {
        self.root.join("settings.json")
    }
    pub fn bases_json(&self) -> PathBuf {
        self.root.join("bases.json")
    }
    pub fn base_file(&self, file: &str) -> PathBuf {
        self.base_dir.join(file)
    }
    pub fn session_disk(&self, id: &str) -> PathBuf {
        self.sessions_dir.join(format!("{id}.qcow2"))
    }
}

fn read_json<T: DeserializeOwned>(path: &Path) -> AppResult<Option<T>> {
    if !path.exists() {
        return Ok(None);
    }
    let data = fs::read(path)?;
    Ok(Some(serde_json::from_slice(&data)?))
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> AppResult<()> {
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(value)?)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Catalogue des images de base proposées.
pub fn base_catalog() -> Vec<BaseImage> {
    let mk = |id: &str, os: OsKind, label: &str| BaseImage {
        id: id.into(),
        os,
        label: label.into(),
        file: format!("base-{id}.qcow2"),
        status: BaseStatus::Missing,
        size_bytes: 0,
        prepared_at: None,
        message: String::new(),
        expires_at: None,
        path: None,
    };
    vec![
        mk("ubuntu-24.04", OsKind::Linux, "Ubuntu 24.04 LTS"),
        mk("debian-13", OsKind::Linux, "Debian 13"),
        mk("windows-eval", OsKind::Windows, "Windows 11 Entreprise — évaluation"),
        mk("windows-pro", OsKind::Windows, "Windows 11 Pro"),
        mk("windows-home", OsKind::Windows, "Windows 11 Famille"),
        mk("windows-custom", OsKind::Windows, "Mon ISO Windows"),
    ]
}

pub struct Store {
    pub paths: Paths,
    pub sessions: Vec<Session>,
    pub settings: Settings,
    pub bases: Vec<BaseImage>,
}

impl Store {
    pub fn load(root: PathBuf) -> AppResult<Self> {
        let settings: Settings = read_json(&root.join("settings.json"))?.unwrap_or_default();
        // Dossier de stockage inaccessible (disque débranché…) : repli sur le dossier de l'application.
        let paths = Paths::new(root.clone(), &settings.storage_dir).or_else(|_| Paths::new(root, ""))?;
        let sessions: Vec<Session> = read_json(&paths.sessions_json())?.unwrap_or_default();
        let saved: Vec<BaseImage> = read_json(&paths.bases_json())?.unwrap_or_default();
        // Fusion catalogue / état sauvegardé (le catalogue fait foi pour la liste).
        let mut bases = base_catalog();
        for b in bases.iter_mut() {
            if let Some(s) = saved.iter().find(|s| s.id == b.id) {
                b.status = s.status;
                b.size_bytes = s.size_bytes;
                b.prepared_at = s.prepared_at;
                b.message = s.message.clone();
                b.expires_at = s.expires_at;
                b.path = s.path.clone();
            }
            if b.status == BaseStatus::Ready && b.path.is_none() {
                b.path = Some(paths.base_file(&b.file).display().to_string());
            }
            // Une préparation interrompue par la fermeture de l'app est en échec.
            if b.status == BaseStatus::Preparing {
                b.status = BaseStatus::Failed;
                b.message = "Préparation interrompue".into();
            }
            let file = b.path.clone().map(PathBuf::from).unwrap_or_else(|| paths.base_file(&b.file));
            if b.status == BaseStatus::Ready && !file.exists() {
                b.status = BaseStatus::Missing;
                b.message = "Fichier introuvable".into();
            }
        }
        Ok(Self { paths, sessions, settings, bases })
    }

    pub fn save_sessions(&self) -> AppResult<()> {
        write_json(&self.paths.sessions_json(), &self.sessions)
    }
    pub fn save_settings(&self) -> AppResult<()> {
        write_json(&self.paths.settings_json(), &self.settings)
    }
    pub fn save_bases(&self) -> AppResult<()> {
        write_json(&self.paths.bases_json(), &self.bases)
    }

    pub fn session(&self, id: &str) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }
    pub fn session_mut(&mut self, id: &str) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| s.id == id)
    }
    /// Chemin réel d'une image mère.
    pub fn base_path(&self, b: &BaseImage) -> PathBuf {
        b.path.clone().map(PathBuf::from).unwrap_or_else(|| self.paths.base_file(&b.file))
    }

    pub fn base(&self, id: &str) -> Option<&BaseImage> {
        self.bases.iter().find(|b| b.id == id)
    }
    pub fn base_mut(&mut self, id: &str) -> Option<&mut BaseImage> {
        self.bases.iter_mut().find(|b| b.id == id)
    }

    /// Met à jour la taille réelle des disques sur le disque hôte.
    pub fn refresh_disk_sizes(&mut self) {
        for s in self.sessions.iter_mut() {
            s.disk_size_bytes = fs::metadata(&s.disk_path).map(|m| m.len()).unwrap_or(0);
        }
        let sizes: Vec<u64> = self
            .bases
            .iter()
            .map(|b| if b.status == BaseStatus::Ready { fs::metadata(self.base_path(b)).map(|m| m.len()).unwrap_or(0) } else { b.size_bytes })
            .collect();
        for (b, size) in self.bases.iter_mut().zip(sizes) {
            b.size_bytes = size;
        }
    }
}
