use crate::ids::Digest;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{what} is not valid: {reason}")]
    Invalid { what: &'static str, reason: String },
    #[error("{what} {id} was not found")]
    NotFound { what: &'static str, id: String },
    #[error("stored artifact {expected} is damaged: its bytes hash to {actual}")]
    DamagedArtifact { expected: Digest, actual: Digest },
    #[error("event log is damaged at entry {seq}: {reason}")]
    DamagedLog { seq: u64, reason: String },
    #[error("the order was recorded, but the shop queue update could not be published")]
    ShopQueueProjection(#[source] Box<Error>),
    #[error("storage failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("encoding failed: {0}")]
    Json(#[from] serde_json::Error),
}

impl Error {
    pub fn invalid(what: &'static str, reason: impl Into<String>) -> Self {
        Self::Invalid {
            what,
            reason: reason.into(),
        }
    }

    pub fn not_found(what: &'static str, id: impl ToString) -> Self {
        Self::NotFound {
            what,
            id: id.to_string(),
        }
    }
}
