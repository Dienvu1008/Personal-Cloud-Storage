//! Local Disk locator format v1 (local-disk-provider.md section 2) and path safety (threat T-10).
//!
//! `"LD" | version (1) | kind | payload`
//! - kind 0x01 managed object: 16-byte storage object id
//! - kind 0x02 user file: UTF-8 relative path, `/`-separated, exactly as on disk (never normalized)
use pcs_domain::storage::ProviderLocator;
use pcs_ports::ProviderError;
use std::path::PathBuf;

pub const LOCATOR_VERSION: u8 = 1;
const KIND_MANAGED: u8 = 0x01;
const KIND_USER_FILE: u8 = 0x02;
pub const MAX_RELATIVE_PATH_BYTES: usize = 4096;

/// Top-level names reserved by PCS inside any root (C-5 condition 10).
pub const RESERVED_NAMES: [&str; 2] = [".pcs-trash", ".pcs-tmp"];
/// Additionally reserved in a managed root.
pub const MANAGED_OBJECTS_DIR: &str = "objects";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Locator {
    Managed([u8; 16]),
    UserFile(String),
}

fn bad(m: &str) -> ProviderError {
    ProviderError::InvalidLocator(m.to_string())
}

impl Locator {
    pub fn encode(&self) -> ProviderLocator {
        let mut v = vec![b'L', b'D', LOCATOR_VERSION];
        match self {
            Locator::Managed(id) => {
                v.push(KIND_MANAGED);
                v.extend_from_slice(id);
            }
            Locator::UserFile(rel) => {
                v.push(KIND_USER_FILE);
                v.extend_from_slice(rel.as_bytes());
            }
        }
        ProviderLocator(v)
    }

    pub fn decode(loc: &ProviderLocator) -> Result<Self, ProviderError> {
        let b = &loc.0;
        if b.len() < 4 || &b[..2] != b"LD" {
            return Err(bad("not a Local Disk locator"));
        }
        if b[2] != LOCATOR_VERSION {
            return Err(bad("unsupported locator version"));
        }
        match b[3] {
            KIND_MANAGED => {
                let id: [u8; 16] = b[4..]
                    .try_into()
                    .map_err(|_| bad("managed locator must hold 16 bytes"))?;
                Ok(Locator::Managed(id))
            }
            KIND_USER_FILE => {
                let rel = std::str::from_utf8(&b[4..]).map_err(|_| bad("path is not UTF-8"))?;
                validate_relative_path(rel)?;
                Ok(Locator::UserFile(rel.to_string()))
            }
            _ => Err(bad("unknown locator kind")),
        }
    }
}

/// Rules for a relative path inside a root. Applied before every file-system access.
pub fn validate_relative_path(rel: &str) -> Result<(), ProviderError> {
    if rel.is_empty() {
        return Err(bad("empty path"));
    }
    if rel.len() > MAX_RELATIVE_PATH_BYTES {
        return Err(bad("path too long"));
    }
    if rel.contains('\\') || rel.contains('\0') {
        return Err(bad("backslash or NUL in path"));
    }
    if rel.starts_with('/') {
        return Err(bad("absolute path"));
    }
    // Drive letters ("C:"), alternate data streams ("a:b") and UNC-like prefixes are rejected.
    if rel.contains(':') {
        return Err(bad("colon in path"));
    }
    let mut first = true;
    for comp in rel.split('/') {
        if comp.is_empty() || comp == "." || comp == ".." {
            return Err(bad("empty, '.' or '..' path component"));
        }
        if comp.chars().any(char::is_control) {
            return Err(bad("control character in path"));
        }
        if first && is_reserved_top_level(comp) {
            return Err(bad("path inside a PCS-reserved directory"));
        }
        first = false;
    }
    Ok(())
}

/// Case-insensitive on purpose: Windows and default macOS file systems are case-insensitive.
/// Trailing dots and spaces are ignored because Windows strips them when opening a path, so
/// `.pcs-trash.` would otherwise reach the reserved directory. The reserved names are ASCII, so an
/// ASCII comparison is exact here (this is not the user-name case folding of O-1).
pub fn is_reserved_top_level(name: &str) -> bool {
    let trimmed = name.trim_end_matches(['.', ' ']);
    RESERVED_NAMES
        .iter()
        .any(|r| r.eq_ignore_ascii_case(trimmed))
}

/// The validated relative path as a root-relative `PathBuf`. It has normal components only, so it
/// cannot name anything outside the root, and the sandbox walks it without following links.
pub fn relative_path(rel: &str) -> Result<PathBuf, ProviderError> {
    validate_relative_path(rel)?;
    let mut p = PathBuf::new();
    for comp in rel.split('/') {
        p.push(comp);
    }
    if p.components()
        .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return Err(bad("path escapes the root"));
    }
    Ok(p)
}

pub fn hex(bytes: &[u8]) -> String {
    const H: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(H[(b >> 4) as usize] as char);
        s.push(H[(b & 15) as usize] as char);
    }
    s
}

pub fn unhex16(s: &str) -> Option<[u8; 16]> {
    if s.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_version_checks() {
        for l in [
            Locator::Managed([7; 16]),
            Locator::UserFile("Docs/Caf\u{e9}.txt".into()),
            Locator::UserFile("a/b/c".into()),
        ] {
            assert_eq!(Locator::decode(&l.encode()).unwrap(), l);
        }
        let mut v = Locator::Managed([1; 16]).encode();
        v.0[2] = 9;
        assert!(Locator::decode(&v).is_err(), "unknown version rejected");
        assert!(Locator::decode(&ProviderLocator(b"LD\x01\x01short".to_vec())).is_err());
        assert!(Locator::decode(&ProviderLocator(b"XX\x01\x01".to_vec())).is_err());
    }

    #[test]
    fn decomposed_names_are_kept_verbatim() {
        let raw = "Cafe\u{301}.txt";
        assert_eq!(
            Locator::decode(&Locator::UserFile(raw.into()).encode()).unwrap(),
            Locator::UserFile(raw.into())
        );
    }

    #[test]
    fn l8_path_validation_rejects_escapes() {
        for bad in [
            "",
            "/etc/passwd",
            "../x",
            "a/../b",
            "a/./b",
            "a//b",
            "a/",
            "C:/x",
            "c:x",
            "a\\b",
            "a\0b",
            "\\\\server\\share",
            ".pcs-trash/x",
            ".PCS-TMP/y",
            ".pcs-trash",
            ".pcs-trash./x",
            ".pcs-tmp /y",
            ".PCS-Trash. . /z",
            "a\u{7}b",
        ] {
            assert!(
                validate_relative_path(bad).is_err(),
                "{bad:?} must be rejected"
            );
        }
        for good in [
            "a",
            "a/b.txt",
            "Caf\u{e9}/x",
            "docs/.pcs-trash/x",
            ".hidden",
            "x .txt",
        ] {
            assert!(
                validate_relative_path(good).is_ok(),
                "{good:?} must be accepted"
            );
        }
        assert!(
            validate_relative_path(&"a/".repeat(3000)).is_err(),
            "too long"
        );
    }

    #[test]
    fn l8_generated_paths_never_escape_the_root() {
        let atoms = [
            "a",
            "..",
            ".",
            "",
            "b",
            "/",
            "\\",
            ":",
            "c:",
            ".pcs-trash",
            "\u{e9}",
        ];
        let mut seed: u64 = 0x1234_5678_9abc_def1;
        for _ in 0..20_000 {
            let mut s = String::new();
            for _ in 0..(1 + seed % 5) {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                s.push_str(atoms[(seed % atoms.len() as u64) as usize]);
                if seed.is_multiple_of(3) {
                    s.push('/');
                }
            }
            if let Ok(p) = relative_path(&s) {
                assert!(p.is_relative(), "{s:?} escaped");
                assert!(p
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_))));
                assert!(!s.split('/').any(|c| c == ".." || c == "."), "{s:?}");
            }
        }
    }

    #[test]
    fn hex_helpers() {
        let id = [0xAB; 16];
        assert_eq!(unhex16(&hex(&id)), Some(id));
        assert_eq!(unhex16("zz"), None);
    }
}
