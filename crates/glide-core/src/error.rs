use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CoreError {
    #[error("key combo is empty")]
    EmptyCombo,
    #[error("unknown key: {0:?}")]
    UnknownKey(String),
    #[error("invalid action: {0}")]
    InvalidAction(String),
}
