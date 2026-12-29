//! Diagnostics: structured, redacted events (M3.0, decision E-2). Standard library only.
//!
//! Redaction is a property of the types, not a convention. A field value can only be a number, a
//! flag, an opaque 16-byte id or a `&'static str` code chosen at compile time. There is no way to
//! pass a dynamic string, so a path, a file name, a secret or an error message from the operating
//! system cannot reach an event by mistake. (INV-14.)
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DiagValue {
    Int(i64),
    Uint(u64),
    Bool(bool),
    /// A fixed code, for example an error class name.
    Code(&'static str),
    /// An opaque identifier (job, object, asset). Shown as hex, never as a name.
    Id([u8; 16]),
}

impl fmt::Debug for DiagValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int(v) => write!(f, "{v}"),
            Self::Uint(v) => write!(f, "{v}"),
            Self::Bool(v) => write!(f, "{v}"),
            Self::Code(v) => write!(f, "{v}"),
            Self::Id(v) => {
                for b in v {
                    write!(f, "{b:02x}")?;
                }
                Ok(())
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagEvent {
    pub level: Level,
    /// A stable event name such as `job.attempt.failed`.
    pub name: &'static str,
    pub fields: Vec<(&'static str, DiagValue)>,
}

impl DiagEvent {
    pub fn new(level: Level, name: &'static str) -> Self {
        Self {
            level,
            name,
            fields: Vec::new(),
        }
    }
    pub fn with(mut self, key: &'static str, value: DiagValue) -> Self {
        self.fields.push((key, value));
        self
    }
}

/// Receives events. Must not block and must not fail the caller.
pub trait Diagnostics: Send + Sync {
    fn emit(&self, event: DiagEvent);
}

/// Discards everything (the default until the composition root installs a sink).
#[derive(Clone, Copy, Debug, Default)]
pub struct NoDiagnostics;

impl Diagnostics for NoDiagnostics {
    fn emit(&self, _event: DiagEvent) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_render_numbers_codes_and_hex_ids_only() {
        let e = DiagEvent::new(Level::Warn, "job.retry")
            .with("attempt", DiagValue::Uint(3))
            .with("class", DiagValue::Code("RETRYABLE"))
            .with("job", DiagValue::Id([0xAB; 16]));
        let text = format!("{:?}", e.fields);
        assert!(text.contains("3") && text.contains("RETRYABLE") && text.contains("abababab"));
        assert!(Level::Debug < Level::Error);
    }
}
