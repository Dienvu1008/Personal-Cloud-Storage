use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DomainError {
    #[error("invalid name: {0}")]
    InvalidName(&'static str),
    #[error("invalid value for {field}: {reason}")]
    Invalid { field: &'static str, reason: String },
    #[error("a folder cannot be moved into itself or its own descendant")]
    FolderCycle,
    #[error("illegal state transition: {0}")]
    IllegalTransition(String),
    #[error("unknown enum value `{value}` for {kind}")]
    UnknownEnum { kind: &'static str, value: String },
}
