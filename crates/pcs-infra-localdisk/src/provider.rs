//! Local Disk provider (local-disk-provider.md). Blocking work runs on the bounded pool; every
//! trait method returns a std-only future (provider-contract.md).
use crate::locator::{self, hex, unhex16, Locator, MANAGED_OBJECTS_DIR};
use crate::meta::Meta;
use crate::pool::Pool;
use crate::stream::{copy_hash, io_err, ChunkHook, CHUNK};
use pcs_domain::enums::ProviderType;
use pcs_domain::storage::ProviderLocator;
use pcs_domain::{AssetId, Sha256Digest};
use pcs_ports::*;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const ROOT_MARKER: &str = "PCS-ROOT.pcs";
pub const RESERVED_MARKER: &str = "PCS-RESERVED.pcs";
pub const README: &str = "README.txt";
pub const TMP_DIR: &str = ".pcs-tmp";
pub const TRASH_DIR: &str = ".pcs-trash";
const SIDECAR_EXT: &str = "meta.pcs";
const OBJECT_EXT: &str = "obj";
const SIDECAR_KEYS: &[&str] = &[
    "object_id",
    "marker",
    "size",
    "payload_hash",
    "hint_asset_id",
    "hint_asset_version",
    "hint_name",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootKind {
    /// PCS-owned storage (internal application storage).
    Managed,
    /// A user-selected folder. Files stay in place. PCS writes only in its reserved directories (O-3).
    UserDirectory,
}

#[derive(Clone, Debug)]
pub struct LocalDiskConfig {
    pub workers: usize,
    pub queue_capacity: usize,
    pub chunk: usize,
}

impl Default for LocalDiskConfig {
    fn default() -> Self {
        Self {
            workers: 4,
            queue_capacity: 64,
            chunk: CHUNK,
        }
    }
}

/// Test hooks: inject I/O errors at named points and pause before chunks. Production uses `NoHooks`.
pub trait IoHooks: ChunkHook + std::fmt::Debug {
    fn inject(&self, _point: &'static str) -> Option<std::io::Error> {
        None
    }
}

#[derive(Debug, Default)]
pub struct NoHooks;
impl ChunkHook for NoHooks {}
impl IoHooks for NoHooks {}

/// What the recovery scan found and did when the provider was opened.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    /// Provider-owned temporary files removed (never user data).
    pub removed_temp_files: usize,
    /// Sidecars whose object was never committed; removed.
    pub removed_uncommitted_sidecars: usize,
    /// Committed objects without a sidecar. Kept and reported, never removed.
    pub orphan_objects: Vec<[u8; 16]>,
    /// Trash items repaired or reported (M2.4).
    pub trash_notes: Vec<String>,
}

#[derive(Debug)]
pub(crate) struct Shared {
    /// Stable provider-owned identity of this root (marker files), distinct from its path.
    pub(crate) root_id: [u8; 16],
    pub(crate) root: PathBuf,
    pub(crate) kind: RootKind,
    pub(crate) chunk: usize,
    pub(crate) hooks: Arc<dyn IoHooks>,
}

#[derive(Debug)]
pub struct LocalDiskProvider {
    shared: Arc<Shared>,
    pool: Pool,
}

pub(crate) fn fp(ctx: &OpContext, name: &'static str) -> PResult<()> {
    ctx.failpoints
        .hit(name)
        .map_err(|c| ProviderError::SimulatedCrash(c.0))
}

pub(crate) fn inject(sh: &Shared, point: &'static str) -> PResult<()> {
    match sh.hooks.inject(point) {
        Some(e) => Err(io_err(e)),
        None => Ok(()),
    }
}

/// Writer that consults the hooks before every write (simulates disk-full mid-stream).
pub(crate) struct HookedWriter<'a> {
    pub(crate) inner: &'a mut File,
    pub(crate) sh: &'a Shared,
    pub(crate) point: &'static str,
}
impl Write for HookedWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Some(e) = self.sh.hooks.inject(self.point) {
            return Err(e);
        }
        self.inner.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

pub(crate) fn write_new_file(path: &Path, text: &str) -> PResult<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(io_err)?;
    f.write_all(text.as_bytes()).map_err(io_err)?;
    f.sync_all().map_err(io_err)
}

fn parse_root_id(m: &Meta) -> Option<[u8; 16]> {
    unhex16(m.get("root_id")?)
}

/// Checks a reserved name without changing anything. `Ok(Some(root id))`: a PCS-owned directory
/// exists. `Ok(None)`: the name is free. `Err`: occupied by content PCS did not create (C-5
/// condition 10). Links are never followed: a link with a reserved name counts as foreign content.
pub(crate) fn check_reserved_dir(root: &Path, name: &str) -> PResult<Option<[u8; 16]>> {
    let dir = root.join(name);
    let occupied = || {
        ProviderError::Permanent(format!(
            "reserved name `{name}` is occupied by content PCS did not create; nothing was changed"
        ))
    };
    match fs::symlink_metadata(&dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io_err(e)),
        Ok(md) if !md.is_dir() => return Err(occupied()),
        Ok(_) => {}
    }
    let text = fs::read_to_string(dir.join(RESERVED_MARKER)).map_err(|_| occupied())?;
    let invalid = || {
        ProviderError::Permanent(format!(
            "`{name}` has an invalid PCS ownership file; nothing was changed"
        ))
    };
    let m = Meta::parse(&text, "reserved", &["name", "root_id"]).map_err(|_| invalid())?;
    parse_root_id(&m).map(Some).ok_or_else(invalid)
}

/// True when `dir` is the top of some PCS root (managed marker or a PCS-owned reserved folder).
pub(crate) fn is_pcs_root(dir: &Path) -> bool {
    dir.join(ROOT_MARKER).is_file()
        || [TMP_DIR, TRASH_DIR]
            .iter()
            .any(|n| dir.join(n).join(RESERVED_MARKER).is_file())
}

/// Creates a PCS-reserved directory with its ownership file and README. The caller has checked
/// with `check_reserved_dir` that the name is free.
pub(crate) fn create_reserved_dir(
    root: &Path,
    name: &str,
    readme: &str,
    root_id: &[u8; 16],
) -> PResult<PathBuf> {
    let dir = root.join(name);
    let marker = dir.join(RESERVED_MARKER);
    fs::create_dir(&dir).map_err(io_err)?;
    let mut m = Meta::new("reserved");
    m.set("name", name).set("root_id", hex(root_id));
    write_new_file(&marker, &m.serialize())?;
    write_new_file(&dir.join(README), readme)?;
    Ok(dir)
}

const TRASH_README: &str = "This folder is the PCS Trash for this storage location.\r\n\r\nFiles deleted in PCS are moved here first and can be restored from PCS.\r\nThey are permanently removed only when you confirm a purge in PCS.\r\n\r\nPCS Trash is NOT a backup. It lives on the same disk as the originals:\r\na disk failure, losing this device, or deleting this folder outside PCS\r\nloses both the originals and the trash.\r\n\r\nDo not edit or move files in this folder by hand. Items PCS cannot read\r\nare shown as damaged and are never removed automatically.\r\n";
const TMP_README: &str =
    "PCS temporary files. Removed automatically by PCS. Contains no finished data.\r\n";

impl LocalDiskProvider {
    pub fn open(
        root: &Path,
        kind: RootKind,
        cfg: LocalDiskConfig,
        hooks: Arc<dyn IoHooks>,
    ) -> PResult<(Self, RecoveryReport)> {
        if !root.exists() && kind == RootKind::Managed {
            fs::create_dir_all(root).map_err(io_err)?;
        }
        let root = fs::canonicalize(root).map_err(io_err)?;
        if !root.is_dir() {
            return Err(ProviderError::Permanent("root is not a directory".into()));
        }
        // One provider instance owns exactly one root. A root inside another PCS root's tree would
        // share or shadow that root's namespace, so it is refused (M2.4 review item 2).
        if root.ancestors().skip(1).any(is_pcs_root) {
            // The message names no path: absolute paths stay out of errors and logs.
            return Err(ProviderError::Permanent(
                "this folder is inside another PCS storage location; nested roots are not supported"
                    .into(),
            ));
        }
        // Everything is checked before anything is created, so a refused folder stays unchanged.
        let marker = root.join(ROOT_MARKER);
        let managed_id = if kind == RootKind::Managed && marker.exists() {
            let text = fs::read_to_string(&marker).map_err(io_err)?;
            let m = Meta::parse(&text, "managed-root", &["format", "root_id"])
                .map_err(|e| ProviderError::Permanent(e.to_string()))?;
            Some(parse_root_id(&m).ok_or_else(|| {
                ProviderError::Permanent("the managed-root marker has no valid root id".into())
            })?)
        } else {
            if kind == RootKind::Managed && fs::read_dir(&root).map_err(io_err)?.next().is_some() {
                return Err(ProviderError::Permanent(
                    "refusing to use a non-empty folder that is not a PCS managed root".into(),
                ));
            }
            None
        };
        let tmp_id = check_reserved_dir(&root, TMP_DIR)?;
        let trash_id = check_reserved_dir(&root, TRASH_DIR)?;
        let known: Vec<[u8; 16]> = [managed_id, tmp_id, trash_id]
            .into_iter()
            .flatten()
            .collect();
        if known.windows(2).any(|w| w[0] != w[1]) {
            return Err(ProviderError::Permanent(
                "the PCS folders in this location belong to different roots (copied or merged \
                 folders); nothing was changed"
                    .into(),
            ));
        }
        let root_id = known.first().copied().unwrap_or_else(crate::uid::unique_id);
        if kind == RootKind::Managed {
            if managed_id.is_none() {
                let mut m = Meta::new("managed-root");
                m.set("format", "1").set("root_id", hex(&root_id));
                write_new_file(&marker, &m.serialize())?;
            }
            let objects = root.join(MANAGED_OBJECTS_DIR);
            if !objects.exists() {
                fs::create_dir(&objects).map_err(io_err)?;
            }
        }
        if tmp_id.is_none() {
            create_reserved_dir(&root, TMP_DIR, TMP_README, &root_id)?;
        }
        if trash_id.is_none() {
            create_reserved_dir(&root, TRASH_DIR, TRASH_README, &root_id)?;
        }
        let shared = Arc::new(Shared {
            root_id,
            root,
            kind,
            chunk: cfg.chunk,
            hooks,
        });
        let report = recover(&shared)?;
        let pool = Pool::new(cfg.workers, cfg.queue_capacity);
        Ok((Self { shared, pool }, report))
    }

    pub fn root(&self) -> &Path {
        &self.shared.root
    }

    /// Stable identity of this root, kept in PCS marker files. One provider instance owns exactly
    /// one root. The catalog can store it to recognize the root after the folder is moved.
    pub fn root_id(&self) -> [u8; 16] {
        self.shared.root_id
    }

    /// Test support: the worker pool.
    pub fn pool(&self) -> &Pool {
        &self.pool
    }

    fn run<T: Send + 'static>(
        &self,
        ctx: &OpContext,
        f: impl FnOnce(&Shared) -> PResult<T> + Send + 'static,
    ) -> BoxFuture<'_, PResult<T>> {
        let sh = self.shared.clone();
        Box::pin(self.pool.run(ctx.cancel.clone(), move || f(&sh)))
    }
}

pub(crate) fn object_path(sh: &Shared, id: &[u8; 16]) -> PathBuf {
    let h = hex(id);
    sh.root
        .join(MANAGED_OBJECTS_DIR)
        .join(&h[..2])
        .join(format!("{h}.{OBJECT_EXT}"))
}
pub(crate) fn sidecar_path(sh: &Shared, id: &[u8; 16]) -> PathBuf {
    let h = hex(id);
    sh.root
        .join(MANAGED_OBJECTS_DIR)
        .join(&h[..2])
        .join(format!("{h}.{SIDECAR_EXT}"))
}
fn tmp_path(sh: &Shared, name: &str) -> PathBuf {
    sh.root.join(TMP_DIR).join(name)
}

/// Resolves a locator to an existing regular file path. Links are never followed.
pub(crate) fn resolve_file(sh: &Shared, loc: &ProviderLocator) -> PResult<PathBuf> {
    let path = locator_path(sh, loc)?;
    let md = fs::symlink_metadata(&path).map_err(io_err)?;
    if md.file_type().is_symlink() {
        return Err(ProviderError::Permanent("links are not followed".into()));
    }
    if !md.is_file() {
        return Err(ProviderError::NotFound);
    }
    Ok(path)
}

/// The path a locator of this root's kind names. The file need not exist.
pub(crate) fn locator_path(sh: &Shared, loc: &ProviderLocator) -> PResult<PathBuf> {
    Ok(match Locator::decode(loc)? {
        Locator::Managed(id) => {
            if sh.kind != RootKind::Managed {
                return Err(ProviderError::InvalidLocator(
                    "managed locator on a user directory".into(),
                ));
            }
            object_path(sh, &id)
        }
        Locator::UserFile(rel) => {
            if sh.kind != RootKind::UserDirectory {
                return Err(ProviderError::InvalidLocator(
                    "user-file locator on a managed root".into(),
                ));
            }
            locator::resolve_under(&sh.root, &rel)?
        }
    })
}

#[derive(Clone, Debug)]
pub(crate) struct Sidecar {
    pub(crate) marker: String,
    pub(crate) size: u64,
    pub(crate) payload_hash: Sha256Digest,
    pub(crate) hints: Option<ObjectHints>,
}

/// Sidecar metadata for object `id`. Shared by `put` and trash restore.
pub(crate) fn sidecar_meta(id: &[u8; 16], s: &Sidecar) -> Meta {
    let mut m = Meta::new("sidecar");
    m.set("object_id", hex(id))
        .set("marker", s.marker.clone())
        .set("size", s.size.to_string())
        .set("payload_hash", s.payload_hash.to_hex());
    if let Some(hn) = &s.hints {
        m.set("hint_asset_id", hex(&hn.asset_id.as_bytes()))
            .set("hint_asset_version", hn.asset_version.to_string())
            .set("hint_name", hn.name.clone());
    }
    m
}

/// Publishes `from` at `to` and fails if `to` exists, atomically (M2.6a).
///
/// `std::fs::rename` replaces an existing destination on Windows and Unix, so an existence check
/// followed by a rename leaves a window in which another process can create the destination, and
/// the rename then destroys its file. A hard link cannot replace anything: `CreateHardLink` and
/// `link(2)` fail with "already exists", and the check and the creation are one file-system step.
/// The caller removes `from` afterwards, which completes a move. `point` names the test hook that
/// runs just before the commit step (a deterministic interleaving for the race tests).
pub(crate) fn link_no_replace(
    sh: &Shared,
    point: &'static str,
    from: &Path,
    to: &Path,
) -> std::io::Result<()> {
    link_no_replace_with(sh.hooks.as_ref(), point, from, to)
}

/// `link_no_replace` for callers that hold hooks but no `Shared` (`LocalDiskFiles`).
pub(crate) fn link_no_replace_with(
    hooks: &dyn IoHooks,
    point: &'static str,
    from: &Path,
    to: &Path,
) -> std::io::Result<()> {
    if let Some(e) = hooks.inject(point) {
        return Err(e);
    }
    fs::hard_link(from, to)
}

/// Maps a failed no-replace publication. An occupied destination is a structured conflict. A file
/// system that cannot create hard links (for example FAT or exFAT) is refused with nothing changed:
/// the operation fails closed instead of falling back to a replacing rename.
pub(crate) fn publish_error(e: std::io::Error) -> ProviderError {
    use std::io::ErrorKind as K;
    match e.kind() {
        K::AlreadyExists => {
            ProviderError::Collision("the destination is occupied; nothing was overwritten".into())
        }
        K::NotFound
        | K::PermissionDenied
        | K::StorageFull
        | K::QuotaExceeded
        | K::ReadOnlyFilesystem => io_err(e),
        kind => ProviderError::Permanent(format!(
            "cannot publish without replacing an existing file ({kind:?}); the file system may \
             not support hard links; nothing was changed"
        )),
    }
}

/// Writes the sidecar of `id` through `.pcs-tmp/` and links it into place. Never overwrites, even
/// when another process creates the sidecar after the check (M2.6a).
pub(crate) fn write_sidecar(sh: &Shared, id: &[u8; 16], s: &Sidecar) -> PResult<()> {
    let final_meta = sidecar_path(sh, id);
    let tmp = tmp_path(sh, &format!("{}.meta.part", hex(id)));
    write_new_file(&tmp, &sidecar_meta(id, s).serialize())?;
    let result = (|| {
        if let Some(parent) = final_meta.parent() {
            fs::create_dir_all(parent).map_err(io_err)?;
        }
        if final_meta.exists() {
            return Err(ProviderError::Collision("sidecar already exists".into()));
        }
        link_no_replace(sh, "ld.sidecar.publish", &tmp, &final_meta).map_err(publish_error)
    })();
    // The temporary name is always removed: on success the sidecar lives on under its final name.
    remove_quietly(&tmp);
    result
}

pub(crate) fn read_sidecar(path: &Path) -> Option<Sidecar> {
    let text = fs::read_to_string(path).ok()?;
    let m = Meta::parse(&text, "sidecar", SIDECAR_KEYS).ok()?;
    let hints = match (
        m.get("hint_asset_id"),
        m.get("hint_asset_version"),
        m.get("hint_name"),
    ) {
        (Some(a), Some(v), Some(n)) => Some(ObjectHints {
            asset_id: AssetId::from_bytes(unhex16(a)?),
            asset_version: v.parse().ok()?,
            name: n.to_string(),
        }),
        _ => None,
    };
    Some(Sidecar {
        marker: m.require("marker").ok()?.to_string(),
        size: m.require("size").ok()?.parse().ok()?,
        // A malformed hash makes the whole sidecar invalid.
        payload_hash: Sha256Digest::from_hex(m.require("payload_hash").ok()?).ok()?,
        hints,
    })
}

pub(crate) fn metadata_of(
    sh: &Shared,
    loc: &ProviderLocator,
    path: &Path,
) -> PResult<ProviderObjectMetadata> {
    let size = fs::metadata(path).map_err(io_err)?.len();
    let mut head = [0u8; 4];
    let is_envelope = File::open(path)
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head))
        .is_ok()
        && &head == b"PCSE";
    let (marker, hints) = match Locator::decode(loc)? {
        Locator::Managed(id) => match read_sidecar(&sidecar_path(sh, &id)) {
            Some(s) => (Some(s.marker), s.hints),
            None => (None, None),
        },
        Locator::UserFile(_) => (None, None),
    };
    Ok(ProviderObjectMetadata {
        locator: loc.clone(),
        size,
        marker,
        hints,
        is_envelope,
    })
}

/// Committed managed objects, sorted by id.
fn managed_ids(sh: &Shared) -> PResult<Vec<[u8; 16]>> {
    let mut ids = Vec::new();
    let objects = sh.root.join(MANAGED_OBJECTS_DIR);
    for shard in fs::read_dir(&objects).map_err(io_err)? {
        let shard = shard.map_err(io_err)?;
        if !shard.file_type().map_err(io_err)?.is_dir() {
            continue;
        }
        for f in fs::read_dir(shard.path()).map_err(io_err)? {
            let name = f.map_err(io_err)?.file_name();
            let name = name.to_string_lossy();
            if let Some(h) = name.strip_suffix(&format!(".{OBJECT_EXT}")) {
                if let Some(id) = unhex16(h) {
                    ids.push(id);
                }
            }
        }
    }
    ids.sort();
    Ok(ids)
}

pub(crate) fn remove_quietly(p: &Path) {
    let _ = fs::remove_file(p);
}

/// Recovery scan at open (local-disk-provider.md sections 3 and 5.5). Touches only PCS-owned files.
/// Trash recovery runs first: it may remove an original or revert a restore, and the object scan
/// below then removes any sidecar left without its object.
fn recover(sh: &Shared) -> PResult<RecoveryReport> {
    let mut r = RecoveryReport::default();
    crate::trash::recover_trash(sh, &mut r)?;
    for e in fs::read_dir(sh.root.join(TMP_DIR)).map_err(io_err)? {
        let e = e.map_err(io_err)?;
        let name = e.file_name();
        if name == RESERVED_MARKER || name == README {
            continue;
        }
        if e.file_type().map_err(io_err)?.is_file() && fs::remove_file(e.path()).is_ok() {
            r.removed_temp_files += 1;
        }
    }
    if sh.kind == RootKind::Managed {
        let objects = sh.root.join(MANAGED_OBJECTS_DIR);
        for shard in fs::read_dir(&objects).map_err(io_err)? {
            let shard = shard.map_err(io_err)?;
            if !shard.file_type().map_err(io_err)?.is_dir() {
                continue;
            }
            for f in fs::read_dir(shard.path()).map_err(io_err)? {
                let f = f.map_err(io_err)?;
                let name = f.file_name().to_string_lossy().into_owned();
                if let Some(h) = name.strip_suffix(&format!(".{SIDECAR_EXT}")) {
                    if let Some(id) = unhex16(h) {
                        if !object_path(sh, &id).exists() && fs::remove_file(f.path()).is_ok() {
                            r.removed_uncommitted_sidecars += 1;
                        }
                    }
                } else if let Some(h) = name.strip_suffix(&format!(".{OBJECT_EXT}")) {
                    if let Some(id) = unhex16(h) {
                        if !sidecar_path(sh, &id).exists() {
                            r.orphan_objects.push(id);
                        }
                    }
                }
            }
        }
        r.orphan_objects.sort();
    }
    Ok(r)
}

fn put_blocking(sh: &Shared, req: PutRequest, ctx: &OpContext) -> PResult<PutOutcome> {
    if sh.kind != RootKind::Managed {
        return Err(ProviderError::Unsupported(
            "put into a user directory (deferred, O-3)",
        ));
    }
    if req.resume.is_some() {
        return Err(ProviderError::Unsupported("resumable put (deferred, O-4)"));
    }
    ctx.check_cancel()?;
    let id = req.object_id.as_bytes();
    let (final_obj, final_meta) = (object_path(sh, &id), sidecar_path(sh, &id));
    if final_obj.exists() || final_meta.exists() {
        return Err(ProviderError::Collision("object id already stored".into()));
    }
    let h = hex(&id);
    let (tmp_obj, tmp_meta) = (
        tmp_path(sh, &format!("{h}.part")),
        tmp_path(sh, &format!("{h}.meta.part")),
    );
    let mut src = File::open(&req.source_path).map_err(io_err)?;
    inject(sh, "ld.put.create")?;
    let mut tmp = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_obj)
        .map_err(io_err)?;
    // From here on, any failure removes the temporary files: nothing becomes visible (CN-3).
    let cleanup = |e: ProviderError| {
        remove_quietly(&tmp_obj);
        remove_quietly(&tmp_meta);
        e
    };
    let (n, digest) = {
        let mut w = HookedWriter {
            inner: &mut tmp,
            sh,
            point: "ld.put.write",
        };
        copy_hash(
            &mut src,
            Some(&mut w),
            sh.chunk,
            ctx,
            req.expected_size,
            sh.hooks.as_ref(),
        )
        .map_err(cleanup)?
    };
    if n != req.expected_size {
        return Err(cleanup(ProviderError::Permanent(format!(
            "source has {n} bytes, expected {}",
            req.expected_size
        ))));
    }
    fp(ctx, "ld.put.after_temp_write")?;
    tmp.sync_all().map_err(io_err).map_err(cleanup)?;
    drop(tmp);
    fp(ctx, "ld.put.after_temp_fsync")?;

    let sidecar = Sidecar {
        marker: req.marker.clone(),
        size: n,
        payload_hash: digest,
        hints: req.hints.clone(),
    };
    write_new_file(&tmp_meta, &sidecar_meta(&id, &sidecar).serialize()).map_err(cleanup)?;
    if let Some(parent) = final_obj.parent() {
        fs::create_dir_all(parent)
            .map_err(io_err)
            .map_err(cleanup)?;
    }
    if final_meta.exists() {
        return Err(cleanup(ProviderError::Collision(
            "object id already stored".into(),
        )));
    }
    // No-replace publication (M3.0, as in M2.6a): a sidecar another process created after the
    // check above stays untouched and the put fails with `Collision`.
    link_no_replace(sh, "ld.put.sidecar.publish", &tmp_meta, &final_meta)
        .map_err(publish_error)
        .map_err(cleanup)?;
    remove_quietly(&tmp_meta);
    fp(ctx, "ld.put.after_sidecar")?;

    // Last point at which cancellation is honored (CN-4).
    if let Err(e) = ctx.check_cancel() {
        remove_quietly(&final_meta);
        return Err(cleanup(e));
    }
    if final_obj.exists() {
        remove_quietly(&final_meta);
        return Err(cleanup(ProviderError::Collision(
            "object id already stored".into(),
        )));
    }
    fp(ctx, "ld.put.before_commit")?;
    // COMMIT POINT: the object becomes visible when this hard link is created. It cannot replace an
    // existing object (an object another process created after the check is never touched). The
    // sidecar written above is ours, so it is removed again on failure. No `Cancelled` after it.
    if let Err(e) = link_no_replace(sh, "ld.put.publish", &tmp_obj, &final_obj) {
        remove_quietly(&final_meta);
        return Err(cleanup(publish_error(e)));
    }
    fp(ctx, "ld.put.after_link")?;
    // The temporary name is no longer needed. A crash before this leaves a `.part` file that the
    // recovery scan removes, while the committed object stays.
    remove_quietly(&tmp_obj);
    fp(ctx, "ld.put.after_commit")?;
    Ok(PutOutcome::Stored {
        locator: Locator::Managed(id).encode(),
        stored_size: n,
        payload_hash: digest,
    })
}

fn get_blocking(sh: &Shared, req: GetRequest, ctx: &OpContext) -> PResult<GetOutcome> {
    if req.resume.is_some() {
        return Err(ProviderError::Unsupported("resumable get (deferred, O-4)"));
    }
    ctx.check_cancel()?;
    let path = resolve_file(sh, &req.locator)?;
    let mut src = File::open(&path).map_err(io_err)?;
    let total = src.metadata().map(|m| m.len()).unwrap_or(0);
    let mut dst = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&req.temp_path)
        .map_err(io_err)?;
    let result = (|| {
        let mut w = HookedWriter {
            inner: &mut dst,
            sh,
            point: "ld.get.write",
        };
        let (n, digest) = copy_hash(
            &mut src,
            Some(&mut w),
            sh.chunk,
            ctx,
            total,
            sh.hooks.as_ref(),
        )?;
        dst.sync_all().map_err(io_err)?;
        Ok(GetOutcome {
            size: n,
            payload_hash: digest,
        })
    })();
    if result.is_err() {
        // Never leave a partial file that could be mistaken for a complete one (CN-5, INV-09).
        drop(dst);
        remove_quietly(&req.temp_path);
    }
    result
}

fn verify_blocking(
    sh: &Shared,
    loc: &ProviderLocator,
    level: VerifyLevel,
    ctx: &OpContext,
) -> PResult<VerificationReport> {
    ctx.check_cancel()?;
    let path = match resolve_file(sh, loc) {
        Ok(p) => p,
        Err(ProviderError::NotFound) => {
            return Ok(VerificationReport {
                exists: false,
                size: None,
                payload_hash: None,
                level,
            })
        }
        Err(e) => return Err(e),
    };
    let size = fs::metadata(&path).map_err(io_err)?.len();
    let payload_hash = match level {
        VerifyLevel::Size => None,
        VerifyLevel::Hash => {
            let mut f = File::open(&path).map_err(io_err)?;
            Some(copy_hash(&mut f, None, sh.chunk, ctx, size, sh.hooks.as_ref())?.1)
        }
    };
    Ok(VerificationReport {
        exists: true,
        size: Some(size),
        payload_hash,
        level,
    })
}

fn list_blocking(sh: &Shared, req: ListRequest, ctx: &OpContext) -> PResult<ProviderPage> {
    match sh.kind {
        RootKind::Managed => {
            let after = match &req.cursor {
                Some(c) => Some(
                    unhex16(&c.0)
                        .ok_or_else(|| ProviderError::Permanent("invalid cursor".into()))?,
                ),
                None => None,
            };
            let limit = req.limit.max(1);
            let ids: Vec<[u8; 16]> = managed_ids(sh)?
                .into_iter()
                .filter(|id| after.is_none_or(|a| *id > a))
                .take(limit)
                .collect();
            let mut items = Vec::with_capacity(ids.len());
            for id in &ids {
                let loc = Locator::Managed(*id).encode();
                items.push(metadata_of(sh, &loc, &object_path(sh, id))?);
            }
            let next = if ids.len() == limit {
                ids.last().map(|id| ProviderCursor(hex(id)))
            } else {
                None
            };
            Ok(ProviderPage { items, next })
        }
        RootKind::UserDirectory => crate::scan::list_user_files(sh, req, ctx),
    }
}

fn find_by_marker_blocking(sh: &Shared, marker: &str) -> PResult<Vec<ProviderObjectMetadata>> {
    if sh.kind != RootKind::Managed {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for id in managed_ids(sh)? {
        if let Some(s) = read_sidecar(&sidecar_path(sh, &id)) {
            let obj = object_path(sh, &id);
            let size_ok = fs::metadata(&obj)
                .map(|m| m.len() == s.size)
                .unwrap_or(false);
            if s.marker == marker && size_ok {
                let loc = Locator::Managed(id).encode();
                out.push(metadata_of(sh, &loc, &obj)?);
            }
        }
    }
    Ok(out)
}

impl DirectoryScan for LocalDiskProvider {
    /// User-directory roots only. A managed root returns `Unsupported`.
    fn scan(&self, req: ScanRequest, ctx: OpContext) -> BoxFuture<'_, PResult<ScanPage>> {
        self.run(&ctx.clone(), move |sh| {
            crate::scan::scan_page(sh, req, &ctx)
        })
    }
}

impl StorageProvider for LocalDiskProvider {
    fn descriptor(&self) -> ProviderDescriptor {
        ProviderDescriptor {
            provider_type: ProviderType::LocalDisk,
            locator_version: u32::from(locator::LOCATOR_VERSION),
            kind: if self.shared.kind == RootKind::Managed {
                "local-disk-managed"
            } else {
                "local-disk-user-directory"
            },
        }
    }
    fn validate_locator(&self, loc: &ProviderLocator) -> PResult<()> {
        match (Locator::decode(loc)?, self.shared.kind) {
            (Locator::Managed(_), RootKind::Managed)
            | (Locator::UserFile(_), RootKind::UserDirectory) => Ok(()),
            _ => Err(ProviderError::InvalidLocator(
                "locator kind does not match this root".into(),
            )),
        }
    }
    fn capabilities(&self) -> BoxFuture<'_, PResult<ProviderCapabilities>> {
        let managed = self.shared.kind == RootKind::Managed;
        Box::pin(async move {
            Ok(ProviderCapabilities {
                put: managed,
                max_object_size: None,
                range_get: false,
                resumable_put: false,
                resumable_get: false,
                trash: crate::trash::TRASH_ENABLED,
                list_objects: true,
                find_by_marker: managed,
                provider_content_hash: Some("SHA-256"),
                free_space: None,
            })
        })
    }
    fn list_objects(
        &self,
        req: ListRequest,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<ProviderPage>> {
        self.run(&ctx.clone(), move |sh| {
            ctx.check_cancel()?;
            list_blocking(sh, req, &ctx)
        })
    }
    fn object_metadata(
        &self,
        locator: ProviderLocator,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<ProviderObjectMetadata>> {
        self.run(&ctx.clone(), move |sh| {
            ctx.check_cancel()?;
            let path = resolve_file(sh, &locator)?;
            metadata_of(sh, &locator, &path)
        })
    }
    fn find_by_marker(
        &self,
        marker: String,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<Vec<ProviderObjectMetadata>>> {
        self.run(&ctx.clone(), move |sh| {
            ctx.check_cancel()?;
            find_by_marker_blocking(sh, &marker)
        })
    }
    fn put(&self, req: PutRequest, ctx: OpContext) -> BoxFuture<'_, PResult<PutOutcome>> {
        self.run(&ctx.clone(), move |sh| put_blocking(sh, req, &ctx))
    }
    fn get(&self, req: GetRequest, ctx: OpContext) -> BoxFuture<'_, PResult<GetOutcome>> {
        self.run(&ctx.clone(), move |sh| get_blocking(sh, req, &ctx))
    }
    fn verify(
        &self,
        locator: ProviderLocator,
        level: VerifyLevel,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<VerificationReport>> {
        self.run(&ctx.clone(), move |sh| {
            verify_blocking(sh, &locator, level, &ctx)
        })
    }
    fn trash(
        &self,
        locator: ProviderLocator,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<TrashOutcome>> {
        self.run(&ctx.clone(), move |sh| {
            crate::trash::trash_blocking(sh, &locator, &ctx)
        })
    }
    fn restore(
        &self,
        req: RestoreRequest,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<RestoreOutcome>> {
        self.run(&ctx.clone(), move |sh| {
            crate::trash::restore_blocking(sh, req, &ctx)
        })
    }
    fn list_trash(&self, ctx: OpContext) -> BoxFuture<'_, PResult<Vec<TrashItem>>> {
        self.run(&ctx.clone(), move |sh| {
            crate::trash::list_trash_blocking(sh, &ctx)
        })
    }
    fn purge(
        &self,
        confirmation: PurgeConfirmation,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<PurgeOutcome>> {
        self.run(&ctx.clone(), move |sh| {
            crate::trash::purge_blocking(sh, confirmation, &ctx)
        })
    }
}
