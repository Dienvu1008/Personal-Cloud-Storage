//! User-directory scanning (D-1, local-disk-provider.md section 7).
//!
//! Depth-first walk in a stable order (names sorted by their encoded bytes), directories before
//! their contents. A page ends after `limit` items. The cursor is the relative position of the last
//! item, so a resumed scan re-reads only the directories on the path to that position. Memory is
//! bounded by the page size plus the directories along the current path, never the whole tree.
//!
//! Never followed: symbolic links, junctions and other reparse points. Never returned: absolute
//! paths, reserved PCS folders at the top level, names that are not valid Unicode (reported).
use crate::locator::{self, Locator, MAX_RELATIVE_PATH_BYTES};
use crate::provider::{is_pcs_root, metadata_of, RootKind, Shared};
use pcs_domain::storage::SourceFingerprint;
use pcs_ports::*;
use std::ffi::OsString;
use std::fs::{self, Metadata};
use std::io::ErrorKind;
use std::path::Path;

/// Deeper trees are reported as unsupported instead of risking unbounded recursion.
pub const MAX_DEPTH: usize = 128;

enum Item {
    Entry(ScanEntry),
    Skipped(SkippedItem),
}

struct Walk<'a> {
    sh: &'a Shared,
    ctx: &'a OpContext,
    limit: usize,
    items: Vec<Item>,
    /// Encoded components of the last emitted item.
    last: Vec<Vec<u8>>,
    full: bool,
}

fn encode_cursor(comps: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    for c in comps {
        out.extend_from_slice(&(c.len() as u32).to_le_bytes());
        out.extend_from_slice(c);
    }
    out
}

fn decode_cursor(b: &[u8]) -> PResult<Vec<Vec<u8>>> {
    let bad = || ProviderError::Permanent("invalid scan cursor".into());
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let len_bytes: [u8; 4] = b
            .get(i..i + 4)
            .ok_or_else(bad)?
            .try_into()
            .map_err(|_| bad())?;
        let len = u32::from_le_bytes(len_bytes) as usize;
        i += 4;
        out.push(b.get(i..i + len).ok_or_else(bad)?.to_vec());
        i += len;
    }
    if out.is_empty() {
        return Err(bad());
    }
    Ok(out)
}

fn display(prefix: &[String], name: &OsString) -> String {
    let mut parts: Vec<String> = prefix.to_vec();
    parts.push(name.to_string_lossy().into_owned());
    parts.join("/")
}

fn kind_detail(e: &std::io::Error) -> String {
    // The error kind only: OS messages can contain absolute paths.
    format!("{:?}", e.kind())
}

fn io_reason(e: &std::io::Error) -> SkipReason {
    if e.kind() == ErrorKind::PermissionDenied {
        SkipReason::PermissionDenied
    } else {
        SkipReason::Io
    }
}

/// True for symbolic links and, on Windows, for any reparse point (junctions, mount points, cloud
/// placeholders). None of them is followed.
fn is_link(md: &Metadata) -> bool {
    if md.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

pub(crate) fn fingerprint(md: &Metadata) -> SourceFingerprint {
    let modified_ns = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_nanos()).ok());
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        let mut v = b"unix".to_vec();
        v.extend_from_slice(&md.dev().to_le_bytes());
        v.extend_from_slice(&md.ino().to_le_bytes());
        Some(v)
    };
    #[cfg(windows)]
    let identity = {
        // Std has no stable file index on Windows. The creation time is extra metadata, not identity.
        use std::os::windows::fs::MetadataExt;
        let mut v = b"wct".to_vec();
        v.extend_from_slice(&md.creation_time().to_le_bytes());
        Some(v)
    };
    #[cfg(not(any(unix, windows)))]
    let identity = None;
    SourceFingerprint {
        size: md.len(),
        modified_ns,
        identity,
    }
}

impl Walk<'_> {
    /// Records an item. Returns false when the page is already full (the item is not recorded).
    fn emit(&mut self, pos: Vec<Vec<u8>>, item: Item) -> bool {
        if self.items.len() >= self.limit {
            self.full = true;
            return false;
        }
        self.items.push(item);
        self.last = pos;
        true
    }

    fn skip(
        &mut self,
        pos: Vec<Vec<u8>>,
        display_path: String,
        reason: SkipReason,
        detail: String,
    ) -> bool {
        self.emit(
            pos,
            Item::Skipped(SkippedItem {
                display_path,
                reason,
                detail,
            }),
        )
    }

    /// Sorted children of `dir`.
    fn children(dir: &Path) -> std::io::Result<Vec<OsString>> {
        let mut names = Vec::new();
        for e in fs::read_dir(dir)? {
            names.push(e?.file_name());
        }
        names.sort_by(|a, b| a.as_encoded_bytes().cmp(b.as_encoded_bytes()));
        Ok(names)
    }

    fn walk(
        &mut self,
        dir: &Path,
        names: Vec<OsString>,
        raw_prefix: &[Vec<u8>],
        prefix: &[String],
        mut after: Option<&[Vec<u8>]>,
    ) -> PResult<()> {
        self.ctx.check_cancel()?;
        for name in names {
            if self.full {
                return Ok(());
            }
            let raw = name.as_encoded_bytes().to_vec();
            // Resume: skip everything up to the cursor position.
            let mut resume_inside: Option<&[Vec<u8>]> = None;
            let mut already_emitted = false;
            if let Some(a) = after {
                match raw.as_slice().cmp(a[0].as_slice()) {
                    std::cmp::Ordering::Less => continue,
                    std::cmp::Ordering::Equal => {
                        already_emitted = true;
                        if a.len() > 1 {
                            resume_inside = Some(&a[1..]);
                        }
                        after = None;
                    }
                    std::cmp::Ordering::Greater => after = None,
                }
            }
            let mut pos = raw_prefix.to_vec();
            pos.push(raw);
            self.visit(dir, &name, pos, prefix, already_emitted, resume_inside)?;
        }
        Ok(())
    }

    fn visit(
        &mut self,
        dir: &Path,
        name: &OsString,
        pos: Vec<Vec<u8>>,
        prefix: &[String],
        already_emitted: bool,
        resume_inside: Option<&[Vec<u8>]>,
    ) -> PResult<()> {
        let path = dir.join(name);
        let shown = display(prefix, name);
        if prefix.is_empty() && locator::is_reserved_top_level(&name.to_string_lossy()) {
            return Ok(()); // PCS's own folders are not user content (I-7, T-16)
        }
        let Some(name_str) = name.to_str().map(str::to_string) else {
            if !already_emitted {
                self.skip(pos, shown, SkipReason::NonUnicodeName, String::new());
            }
            return Ok(());
        };
        let md = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) => {
                if !already_emitted {
                    self.skip(pos, shown, io_reason(&e), kind_detail(&e));
                }
                return Ok(());
            }
        };
        let mut comps = prefix.to_vec();
        comps.push(name_str);
        let rel = comps.join("/");
        let unsupported =
            locator::validate_relative_path(&rel).is_err() || rel.len() > MAX_RELATIVE_PATH_BYTES;
        if is_link(&md) {
            if !already_emitted {
                self.skip(pos, shown, SkipReason::Link, String::new());
            }
        } else if md.is_dir() {
            if unsupported || comps.len() > MAX_DEPTH {
                if !already_emitted {
                    self.skip(pos, shown, SkipReason::UnsupportedPath, String::new());
                }
                return Ok(());
            }
            if is_pcs_root(&path) {
                if !already_emitted {
                    self.skip(pos, shown, SkipReason::NestedRoot, String::new());
                }
                return Ok(());
            }
            // Read the directory before emitting it, so an unreadable directory is one skipped item.
            let names = match Self::children(&path) {
                Ok(n) => n,
                Err(e) => {
                    if !already_emitted {
                        let reason = if e.kind() == ErrorKind::PermissionDenied {
                            SkipReason::PermissionDenied
                        } else {
                            SkipReason::UnreadableDirectory
                        };
                        self.skip(pos, shown, reason, kind_detail(&e));
                    }
                    return Ok(());
                }
            };
            if !already_emitted
                && !self.emit(
                    pos.clone(),
                    Item::Entry(ScanEntry::Directory {
                        components: comps.clone(),
                    }),
                )
            {
                return Ok(());
            }
            self.walk(&path, names, &pos, &comps, resume_inside)?;
        } else if md.is_file() {
            if already_emitted {
                return Ok(());
            }
            if unsupported {
                self.skip(pos, shown, SkipReason::UnsupportedPath, String::new());
                return Ok(());
            }
            self.emit(
                pos,
                Item::Entry(ScanEntry::File(ScannedFile {
                    locator: Locator::UserFile(rel).encode(),
                    components: comps,
                    fingerprint: fingerprint(&md),
                })),
            );
        } else if !already_emitted {
            self.skip(pos, shown, SkipReason::NotAFile, String::new());
        }
        Ok(())
    }
}

/// One page of the scan of a user-directory root.
pub(crate) fn scan_page(sh: &Shared, req: ScanRequest, ctx: &OpContext) -> PResult<ScanPage> {
    if sh.kind != RootKind::UserDirectory {
        return Err(ProviderError::Unsupported(
            "directory scan of a managed root",
        ));
    }
    let after = match &req.cursor {
        Some(c) => Some(decode_cursor(&c.0)?),
        None => None,
    };
    let names = Walk::children(&sh.root).map_err(crate::stream::io_err)?;
    let mut w = Walk {
        sh,
        ctx,
        limit: req.limit.max(1),
        items: Vec::new(),
        last: Vec::new(),
        full: false,
    };
    let root = w.sh.root.clone();
    w.walk(&root, names, &[], &[], after.as_deref())?;
    let next = w.full.then(|| ScanCursor(encode_cursor(&w.last)));
    let mut entries = Vec::new();
    let mut skipped = Vec::new();
    for it in w.items {
        match it {
            Item::Entry(e) => entries.push(e),
            Item::Skipped(s) => skipped.push(s),
        }
    }
    Ok(ScanPage {
        entries,
        skipped,
        next,
    })
}

/// `list_objects` on a user-directory root: the files of one scan page.
pub(crate) fn list_user_files(
    sh: &Shared,
    req: ListRequest,
    ctx: &OpContext,
) -> PResult<ProviderPage> {
    let cursor = match &req.cursor {
        Some(c) => {
            Some(ScanCursor(crate::trash::unhex(&c.0).ok_or_else(|| {
                ProviderError::Permanent("invalid cursor".into())
            })?))
        }
        None => None,
    };
    let page = scan_page(
        sh,
        ScanRequest {
            cursor,
            limit: req.limit,
        },
        ctx,
    )?;
    let mut items = Vec::new();
    for e in page.entries {
        if let ScanEntry::File(f) = e {
            // A file removed since the scan read its directory is simply absent from the page.
            match crate::provider::resolve_file(sh, &f.locator) {
                Ok(path) => items.push(metadata_of(sh, &f.locator, &path)?),
                Err(ProviderError::NotFound) => {}
                Err(e) => return Err(e),
            }
        }
    }
    Ok(ProviderPage {
        items,
        next: page.next.map(|c| ProviderCursor(locator::hex(&c.0))),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_round_trip_and_rejects_garbage() {
        let c = vec![b"a".to_vec(), vec![], b"\xffz".to_vec()];
        assert_eq!(decode_cursor(&encode_cursor(&c)).unwrap(), c);
        assert!(decode_cursor(&[1, 0, 0]).is_err());
        assert!(decode_cursor(&[9, 0, 0, 0, b'a']).is_err());
        assert!(decode_cursor(&[]).is_err());
    }
}
