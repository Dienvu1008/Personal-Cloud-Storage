//! Name validation and normalization (ADR-0018 C-4: lower-casing only, no full Unicode NFC yet).
use crate::DomainError;

pub const MAX_NAME_BYTES: usize = 255;

/// Validates a display name for a folder or entry.
/// Rejects empty names, `.` and `..`, path separators, NUL and control characters, and over-long names.
pub fn validate_name(name: &str) -> Result<(), DomainError> {
    if name.is_empty() {
        return Err(DomainError::InvalidName("empty"));
    }
    if name.len() > MAX_NAME_BYTES {
        return Err(DomainError::InvalidName("too long"));
    }
    if name == "." || name == ".." {
        return Err(DomainError::InvalidName("reserved"));
    }
    if name
        .chars()
        .any(|c| c == '/' || c == '\\' || c.is_control())
    {
        return Err(DomainError::InvalidName(
            "contains a path separator or control character",
        ));
    }
    if name.trim() != name {
        return Err(DomainError::InvalidName("leading or trailing whitespace"));
    }
    Ok(())
}

/// Key used for uniqueness and sorting.
pub fn normalize(name: &str) -> String {
    name.to_lowercase()
}

/// Extension without the dot, lower-cased. Empty when there is none.
pub fn extension_of(name: &str) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => name[i + 1..].to_lowercase(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validation_rules() {
        assert!(validate_name("Report.pdf").is_ok());
        for bad in [
            "",
            ".",
            "..",
            "a/b",
            "a\\b",
            "a\0b",
            " x",
            "x ",
            "tab\there",
        ] {
            assert!(validate_name(bad).is_err(), "{bad:?} must be rejected");
        }
        assert!(validate_name(&"x".repeat(256)).is_err());
    }
    #[test]
    fn normalize_and_extension() {
        assert_eq!(normalize("Report.PDF"), "report.pdf");
        assert_eq!(extension_of("a.tar.GZ"), "gz");
        assert_eq!(extension_of(".hidden"), "");
        assert_eq!(extension_of("noext"), "");
    }
}
