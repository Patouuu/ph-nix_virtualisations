//! Type d'erreur unique, sérialisé en message lisible pour le frontend.

use serde::{Serialize, Serializer};

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("{0}")]
    Msg(String),
    #[error("Erreur d'entrée/sortie : {0}")]
    Io(#[from] std::io::Error),
    #[error("Erreur JSON : {0}")]
    Json(#[from] serde_json::Error),
    #[error("Erreur réseau : {0}")]
    Http(#[from] reqwest::Error),
}

impl AppError {
    pub fn msg(s: impl Into<String>) -> Self {
        AppError::Msg(s.into())
    }
}

impl Serialize for AppError {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

pub type AppResult<T> = Result<T, AppError>;

/// Raccourci : `bail!("message {}", x)`.
#[macro_export]
macro_rules! bail {
    ($($arg:tt)*) => { return Err($crate::error::AppError::Msg(format!($($arg)*))) };
}
