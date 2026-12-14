//! Client QMP minimaliste (QEMU Machine Protocol) sur TCP local.
//!
//! Une connexion persistante par VM : une tâche lit les lignes JSON, transmet
//! les réponses (`return` / `error`) à la commande en attente et les événements
//! (`SHUTDOWN`, `STOP`, `RESUME`…) au gestionnaire fourni.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::tcp::OwnedWriteHalf;
use tokio::net::TcpStream;
use tokio::sync::{oneshot, Mutex};

use crate::error::{AppError, AppResult};

pub type EventHandler = Arc<dyn Fn(QmpEvent) + Send + Sync>;

#[derive(Debug, Clone)]
pub enum QmpEvent {
    Event(String, Value),
    Closed,
}

pub struct QmpClient {
    writer: Mutex<OwnedWriteHalf>,
    pending: Arc<std::sync::Mutex<Option<oneshot::Sender<Result<Value, String>>>>>,
    /// Sérialise les commandes : une seule en vol à la fois.
    exec_lock: Mutex<()>,
}

impl QmpClient {
    /// Se connecte (avec réessais pendant `wait`), lit la bannière et négocie les capacités.
    pub async fn connect(port: u16, wait: Duration, on_event: EventHandler) -> AppResult<Arc<Self>> {
        let deadline = tokio::time::Instant::now() + wait;
        let stream = loop {
            match TcpStream::connect(("127.0.0.1", port)).await {
                Ok(s) => break s,
                Err(e) => {
                    if tokio::time::Instant::now() >= deadline {
                        return Err(AppError::msg(format!("QMP injoignable sur le port {port} : {e}")));
                    }
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }
            }
        };
        stream.set_nodelay(true).ok();
        let (rd, wr) = stream.into_split();
        let mut lines = BufReader::new(rd).lines();

        // Bannière {"QMP": {...}}
        let greeting = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
            .await
            .map_err(|_| AppError::msg("QMP : pas de bannière"))??
            .ok_or_else(|| AppError::msg("QMP : connexion fermée"))?;
        let g: Value = serde_json::from_str(&greeting)?;
        if g.get("QMP").is_none() {
            return Err(AppError::msg(format!("QMP : bannière inattendue : {greeting}")));
        }

        let pending: Arc<std::sync::Mutex<Option<oneshot::Sender<Result<Value, String>>>>> =
            Arc::new(std::sync::Mutex::new(None));
        let client = Arc::new(Self { writer: Mutex::new(wr), pending: pending.clone(), exec_lock: Mutex::new(()) });

        tokio::spawn(async move {
            loop {
                match lines.next_line().await {
                    Ok(Some(line)) => {
                        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                        if let Some(ev) = v.get("event").and_then(|e| e.as_str()) {
                            on_event(QmpEvent::Event(ev.to_string(), v.get("data").cloned().unwrap_or(Value::Null)));
                        } else if v.get("return").is_some() || v.get("error").is_some() {
                            let tx = pending.lock().unwrap().take();
                            if let Some(tx) = tx {
                                let res = match v.get("error") {
                                    Some(err) => Err(err
                                        .get("desc")
                                        .and_then(|d| d.as_str())
                                        .unwrap_or("erreur QMP")
                                        .to_string()),
                                    None => Ok(v["return"].clone()),
                                };
                                let _ = tx.send(res);
                            }
                        }
                    }
                    _ => break,
                }
            }
            // Débloque une éventuelle commande en attente.
            if let Some(tx) = pending.lock().unwrap().take() {
                let _ = tx.send(Err("connexion QMP fermée".into()));
            }
            on_event(QmpEvent::Closed);
        });

        client.execute("qmp_capabilities", Value::Null).await?;
        Ok(client)
    }

    pub async fn execute(&self, command: &str, args: Value) -> AppResult<Value> {
        let _guard = self.exec_lock.lock().await;
        let (tx, rx) = oneshot::channel();
        *self.pending.lock().unwrap() = Some(tx);
        let msg = if args.is_null() {
            json!({ "execute": command })
        } else {
            json!({ "execute": command, "arguments": args })
        };
        let mut line = serde_json::to_vec(&msg)?;
        line.push(b'\n');
        {
            let mut w = self.writer.lock().await;
            w.write_all(&line).await?;
            w.flush().await?;
        }
        match tokio::time::timeout(Duration::from_secs(10), rx).await {
            Ok(Ok(Ok(v))) => Ok(v),
            Ok(Ok(Err(e))) => Err(AppError::msg(format!("QMP {command} : {e}"))),
            Ok(Err(_)) => Err(AppError::msg(format!("QMP {command} : connexion fermée"))),
            Err(_) => {
                self.pending.lock().unwrap().take();
                Err(AppError::msg(format!("QMP {command} : délai dépassé")))
            }
        }
    }

    /// Coupe-circuit : connecte/déconnecte la carte réseau virtuelle à chaud.
    pub async fn set_link(&self, up: bool) -> AppResult<()> {
        self.execute("set_link", json!({ "name": "net0", "up": up })).await.map(|_| ())
    }

    /// Arrêt propre ACPI (bouton d'alimentation virtuel).
    pub async fn system_powerdown(&self) -> AppResult<()> {
        self.execute("system_powerdown", Value::Null).await.map(|_| ())
    }

    pub async fn quit(&self) -> AppResult<()> {
        self.execute("quit", Value::Null).await.map(|_| ())
    }

    /// Mot de passe de la console VNC locale (8 caractères max).
    pub async fn set_vnc_password(&self, password: &str) -> AppResult<()> {
        self.execute("set_password", json!({ "protocol": "vnc", "password": password })).await.map(|_| ())
    }

    pub async fn stop(&self) -> AppResult<()> {
        self.execute("stop", Value::Null).await.map(|_| ())
    }

    pub async fn cont(&self) -> AppResult<()> {
        self.execute("cont", Value::Null).await.map(|_| ())
    }

    pub async fn change_cdrom(&self, iso: &str) -> AppResult<()> {
        self.execute(
            "blockdev-change-medium",
            json!({ "id": "cdrom0", "filename": iso, "format": "raw", "read-only-mode": "read-only" }),
        )
        .await
        .map(|_| ())
    }

    pub async fn eject_cdrom(&self) -> AppResult<()> {
        self.execute("eject", json!({ "id": "cdrom0", "force": true })).await.map(|_| ())
    }
}
