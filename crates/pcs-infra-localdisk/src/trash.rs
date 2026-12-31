//! Provider trash, restore and purge (C-5, local-disk-provider.md section 5).
//!
//! Each item is a directory `.pcs-trash/<trash id>/` with `meta.pcs` (the journal) and `payload`.
//! Every state change rewrites `meta.pcs` through `meta.pcs.part` and a rename, so an interrupted
//! operation is always resumed or rolled back by `recover_trash` at the next open (section 5.5).
//! Trash, restore and purge check cancellation only before they start (CN-6).
use crate::locator::{self, hex, Locator};
use crate::meta::Meta;
use crate::provider::{
    fp, link_owned, locator_path, publish_error, read_sidecar, remove_quietly, resolve_file,
    rollback_published, sidecar_path, write_new_file, write_sidecar, HookedWriter, RecoveryReport,
    RootKind, Shared, Sidecar, README, RESERVED_MARKER, TRASH_DIR,
};
use crate::sandbox::FileId;
use crate::stream::{copy_hash, io_err};
use pcs_domain::delete::Confirmation;
use pcs_domain::storage::ProviderLocator;
use pcs_domain::{AssetId, Millis, Sha256Digest};
use pcs_ports::*;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub(crate) const TRASH_ENABLED: bool = true;

pub const META_FILE: &str = "meta.pcs";
const META_PART: &str = "meta.pcs.part";
pub const PAYLOAD_FILE: &str = "payload";
const PAYLOAD_PART: &str = "payload.part";
/// Suffix of the temporary copy next to a restore target when the restore crosses volumes.
pub const RESTORE_PART_SUFFIX: &str = ".pcs-part";
const META_KIND: &str = "trash";
const META_KEYS: &[&str] = &[
    "trash_id",
    "root_id",
    "state",
    "method",
    "provider",
    "object_kind",
    "original_locator",
    "original_relative_path",
    "size",
    "payload_hash",
    "trashed_at",
    "restore_target",
    "marker",
    "hint_asset_id",
    "hint_asset_version",
    "hint_name",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Preparing,
    Trashed,
    Restoring,
    Restored,
    Purging,
    Damaged,
}

impl State {
    fn as_str(self) -> &'static str {
        match self {
            State::Preparing => "PREPARING",
            State::Trashed => "TRASHED",
            State::Restoring => "RESTORING",
            State::Restored => "RESTORED",
            State::Purging => "PURGING",
            State::Damaged => "DAMAGED",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "PREPARING" => State::Preparing,
            "TRASHED" => State::Trashed,
            "RESTORING" => State::Restoring,
            "RESTORED" => State::Restored,
            "PURGING" => State::Purging,
            "DAMAGED" => State::Damaged,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Method {
    Rename,
    Copy,
}

impl Method {
    fn as_str(self) -> &'static str {
        match self {
            Method::Rename => "rename",
            Method::Copy => "copy",
        }
    }
}

/// The parsed journal of one trash item.
#[derive(Clone, Debug)]
struct Record {
    trash_id: String,
    /// The root that wrote this item. An item copied in from another root is never acted on.
    root_id: [u8; 16],
    state: State,
    method: Method,
    original: ProviderLocator,
    size: u64,
    payload_hash: Option<Sha256Digest>,
    trashed_at: Millis,
    restore_target: Option<ProviderLocator>,
    /// The managed object's sidecar (marker and hints), so restore can rebuild it.
    sidecar: Option<Sidecar>,
}

pub(crate) fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

fn now_ms() -> Millis {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn provider_kind(sh: &Shared) -> &'static str {
    match sh.kind {
        RootKind::Managed => "local-disk-managed",
        RootKind::UserDirectory => "local-disk-user-directory",
    }
}

fn serialize(provider: &str, r: &Record) -> String {
    let mut m = Meta::new(META_KIND);
    m.set("trash_id", r.trash_id.clone())
        .set("root_id", hex(&r.root_id))
        .set("state", r.state.as_str())
        .set("method", r.method.as_str())
        .set("provider", provider)
        .set("original_locator", hex(&r.original.0))
        .set("size", r.size.to_string())
        .set("trashed_at", r.trashed_at.to_string());
    // Human-readable copies of the locator, for someone inspecting the folder. Not read back.
    match Locator::decode(&r.original) {
        Ok(Locator::Managed(id)) => {
            m.set("object_kind", "managed")
                .set("original_relative_path", format!("objects/{}", hex(&id)));
        }
        Ok(Locator::UserFile(rel)) => {
            m.set("object_kind", "user-file")
                .set("original_relative_path", rel);
        }
        Err(_) => {}
    }
    if let Some(h) = &r.payload_hash {
        m.set("payload_hash", h.to_hex());
    }
    if let Some(t) = &r.restore_target {
        m.set("restore_target", hex(&t.0));
    }
    if let Some(s) = &r.sidecar {
        m.set("marker", s.marker.clone());
        if let Some(hn) = &s.hints {
            m.set("hint_asset_id", hex(&hn.asset_id.as_bytes()))
                .set("hint_asset_version", hn.asset_version.to_string())
                .set("hint_name", hn.name.clone());
        }
    }
    m.serialize()
}

fn parse_record(text: &str) -> Option<Record> {
    let m = Meta::parse(text, META_KIND, META_KEYS).ok()?;
    let size: u64 = m.require("size").ok()?.parse().ok()?;
    let payload_hash = match m.get("payload_hash") {
        Some(h) => Some(Sha256Digest::from_hex(h).ok()?),
        None => None,
    };
    let hints = match (
        m.get("hint_asset_id"),
        m.get("hint_asset_version"),
        m.get("hint_name"),
    ) {
        (Some(a), Some(v), Some(n)) => Some(ObjectHints {
            asset_id: AssetId::from_bytes(locator::unhex16(a)?),
            asset_version: v.parse().ok()?,
            name: n.to_string(),
        }),
        (None, None, None) => None,
        _ => return None,
    };
    let sidecar = match (m.get("marker"), payload_hash) {
        (Some(marker), Some(h)) => Some(Sidecar {
            marker: marker.to_string(),
            size,
            payload_hash: h,
            hints,
        }),
        _ => None,
    };
    Some(Record {
        trash_id: m.require("trash_id").ok()?.to_string(),
        root_id: locator::unhex16(m.require("root_id").ok()?)?,
        state: State::parse(m.require("state").ok()?)?,
        method: match m.require("method").ok()? {
            "rename" => Method::Rename,
            "copy" => Method::Copy,
            _ => return None,
        },
        original: ProviderLocator(unhex(m.require("original_locator").ok()?)?),
        size,
        payload_hash,
        trashed_at: m.require("trashed_at").ok()?.parse().ok()?,
        restore_target: match m.get("restore_target") {
            Some(t) => Some(ProviderLocator(unhex(t)?)),
            None => None,
        },
        sidecar,
    })
}

/// Root-relative path of the trash folder (all paths in this module are relative to the root).
fn trash_root() -> PathBuf {
    PathBuf::from(TRASH_DIR)
}

/// Rewrites the journal atomically: `meta.pcs.part`, then rename over `meta.pcs`.
fn write_record(sh: &Shared, dir: &Path, r: &Record) -> PResult<()> {
    let part = dir.join(META_PART);
    remove_quietly(&sh.fs, &part);
    write_new_file(&sh.fs, &part, &serialize(provider_kind(sh), r))?;
    // The journal is a PCS-owned name inside a PCS-owned directory: replacing it is the point.
    sh.fs
        .rename_owned(&part, &dir.join(META_FILE))
        .map_err(io_err)
}

/// `None` when the journal is missing, unreadable or does not belong to this directory.
fn read_record(sh: &Shared, dir: &Path, name: &str) -> Option<Record> {
    let r = parse_record(&sh.fs.read_to_string(&dir.join(META_FILE)).ok()?)?;
    (r.trash_id == name).then_some(r)
}

/// A trash reference names exactly one entry directly inside `.pcs-trash/`.
fn parse_ref(t: &TrashRef) -> PResult<String> {
    let bad = || ProviderError::InvalidLocator("invalid trash reference".into());
    let name = std::str::from_utf8(&t.0).map_err(|_| bad())?;
    if name.contains('/') || name == RESERVED_MARKER || name == README {
        return Err(bad());
    }
    locator::validate_relative_path(name).map_err(|_| bad())?;
    Ok(name.to_string())
}

/// Trash id: `t` + a collision-resistant 128-bit operation id (`uid.rs`). It never encodes the
/// object, the path or the time (the time is kept separately as `trashed_at`), so a reference
/// held for an earlier trash of the same object never names a later one.
fn new_trash_id() -> String {
    format!("t{}", hex(&crate::uid::unique_id()))
}

fn is_present(sh: &Shared, p: &Path) -> bool {
    sh.fs.is_file(p)
}

/// Operations that already started run to a consistent state, so their copies ignore cancellation.
fn uncancellable(ctx: &OpContext) -> OpContext {
    OpContext::new(&ctx.op_id, &ctx.idempotency_key).with_failpoints(ctx.failpoints.clone())
}

fn hash_file(sh: &Shared, p: &Path, ctx: &OpContext) -> PResult<(u64, Sha256Digest)> {
    let mut f = sh.fs.open_read(p).map_err(io_err)?;
    let len = f.metadata().map_err(io_err)?.len();
    copy_hash(&mut f, None, sh.chunk, ctx, len, sh.hooks.as_ref())
}

/// Removes the source of a move after the destination was published. If that fails, the published
/// destination (which this move created, as a no-replace link) is removed again, so a failed move
/// leaves the source in place and the destination absent.
fn remove_source(sh: &Shared, from: &Path, published: &Path, id: &FileId) -> PResult<()> {
    let removed = match sh.hooks.inject("ld.move.remove_source") {
        Some(e) => Err(e),
        None => sh.fs.remove_file(from),
    };
    removed.map_err(|e| {
        // Only the link this move created is removed again. If the name now refers to another
        // file, that file is not ours and stays.
        rollback_published(sh, published, id);
        io_err(e)
    })
}

/// Moves `from` to `to` without ever replacing an existing `to` (M2.6a).
///
/// Same volume: `to` is published as a hard link of `from`, which fails atomically if `to` exists,
/// and then `from` is removed. Another volume (the link reports `CrossesDevices`): `before_copy`
/// journals the switch, then the file is copied to `part`, verified by re-reading, published at
/// `to` the same no-replace way, and only then is `from` removed (C-5 condition 8).
///
/// On any error other than a simulated crash, nothing was moved: `from` is in place and `to` is
/// either absent or a file this move did not create (it is never touched).
fn move_file(
    sh: &Shared,
    from: &Path,
    to: &Path,
    part: &Path,
    ctx: &OpContext,
    before_copy: &mut dyn FnMut() -> PResult<()>,
) -> PResult<(Method, Option<Sha256Digest>)> {
    // Early, cheap refusal. The guarantee does not depend on it: the publication below is atomic.
    if sh.fs.exists(to) {
        return Err(ProviderError::Collision("move target exists".into()));
    }
    // The identity of the file being moved. It is also the identity of the new name once linked.
    let from_id = sh.fs.file_id(from).map_err(io_err)?;
    let linked = match sh.hooks.inject("ld.move.rename") {
        Some(e) => Err(e),
        None => link_owned(sh, "ld.move.publish", from, &from_id, to),
    };
    match linked {
        Ok(()) => {
            fp(ctx, "ld.move.after_link")?;
            remove_source(sh, from, to, &from_id)?;
            return Ok((Method::Rename, None));
        }
        Err(e) if e.kind() == ErrorKind::CrossesDevices => {}
        Err(e) => return Err(publish_error(e)),
    }
    before_copy()?;
    let ctx = uncancellable(ctx);
    let mut src = sh.fs.open_read(from).map_err(io_err)?;
    let expected = src.metadata().map_err(io_err)?.len();
    let (mut dst, part_id) = sh.fs.create_new_owned(part).map_err(io_err)?;
    let copied = (|| {
        let mut w = HookedWriter {
            inner: &mut dst,
            sh,
            point: "ld.move.write",
        };
        let r = copy_hash(
            &mut src,
            Some(&mut w),
            sh.chunk,
            &ctx,
            expected,
            sh.hooks.as_ref(),
        )?;
        dst.sync_all().map_err(io_err)?;
        Ok(r)
    })();
    drop(dst);
    let (n, h1) = match copied {
        Ok(v) => v,
        Err(e) => {
            remove_quietly(&sh.fs, part);
            return Err(e);
        }
    };
    fp(&ctx, "ld.move.after_part_write")?;
    if let Some(e) = sh.hooks.inject("ld.move.verify") {
        remove_quietly(&sh.fs, part);
        return Err(io_err(e));
    }
    let (n2, h2) = hash_file(sh, part, &ctx).inspect_err(|_| remove_quietly(&sh.fs, part))?;
    if n != expected || n2 != n || h2 != h1 {
        remove_quietly(&sh.fs, part);
        return Err(ProviderError::Permanent(
            "copy verification failed; the original was kept".into(),
        ));
    }
    // Publish the verified copy without replacing anything, then drop its temporary name.
    link_owned(sh, "ld.move.publish", part, &part_id, to).map_err(|e| {
        remove_quietly(&sh.fs, part);
        publish_error(e)
    })?;
    remove_quietly(&sh.fs, part);
    fp(&ctx, "ld.move.after_copy")?;
    remove_source(sh, from, to, &part_id)?;
    Ok((Method::Copy, Some(h1)))
}

/// Removes the files PCS writes in an item directory, the journal last, then the directory.
/// Anything else found there is kept and reported.
fn remove_item_dir(sh: &Shared, dir: &Path) -> PResult<()> {
    for f in [PAYLOAD_FILE, PAYLOAD_PART, META_PART, META_FILE] {
        match sh.fs.remove_file(&dir.join(f)) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(io_err(e)),
        }
    }
    sh.fs.remove_dir(dir).map_err(|e| match e.kind() {
        ErrorKind::DirectoryNotEmpty => ProviderError::Permanent(
            "the trash item contains files PCS did not write; they were kept".into(),
        ),
        _ => io_err(e),
    })
}

fn managed_id(loc: &ProviderLocator) -> Option<[u8; 16]> {
    match Locator::decode(loc) {
        Ok(Locator::Managed(id)) => Some(id),
        _ => None,
    }
}

pub(crate) fn trash_blocking(
    sh: &Shared,
    loc: &ProviderLocator,
    ctx: &OpContext,
) -> PResult<TrashOutcome> {
    ctx.check_cancel()?;
    let original = resolve_file(sh, loc)?;
    let size = sh.fs.stat(&original).map_err(io_err)?.len;
    let id = managed_id(loc);
    let sidecar = id.and_then(|id| read_sidecar(&sh.fs, &sidecar_path(&id)));
    let at = now_ms();
    let name = new_trash_id();
    let dir = trash_root().join(&name);
    if let Some(e) = sh.hooks.inject("ld.trash.slot") {
        return Err(io_err(e));
    }
    // create_dir never reuses an existing slot: AlreadyExists becomes `Collision` (T-14).
    sh.fs.create_dir(&dir).map_err(io_err)?;
    let mut rec = Record {
        trash_id: name.clone(),
        root_id: sh.root_id,
        state: State::Preparing,
        method: Method::Rename,
        original: loc.clone(),
        size,
        payload_hash: sidecar.as_ref().map(|s| s.payload_hash),
        trashed_at: at,
        restore_target: None,
        sidecar: sidecar.clone(),
    };
    if let Err(e) = write_record(sh, &dir, &rec) {
        let _ = remove_item_dir(sh, &dir);
        return Err(e);
    }
    fp(ctx, "ld.trash.after_prepare")?;
    let moved = {
        let mut journal_copy = || {
            rec.method = Method::Copy;
            write_record(sh, &dir, &rec)
        };
        move_file(
            sh,
            &original,
            &dir.join(PAYLOAD_FILE),
            &dir.join(PAYLOAD_PART),
            ctx,
            &mut journal_copy,
        )
    };
    let (method, copy_hash) = match moved {
        Ok(v) => v,
        Err(ProviderError::SimulatedCrash(p)) => return Err(ProviderError::SimulatedCrash(p)),
        Err(e) => {
            // The original is still in place (move_file only removes it after a verified copy).
            if is_present(sh, &original) {
                let _ = remove_item_dir(sh, &dir);
            }
            return Err(e);
        }
    };
    rec.method = method;
    if copy_hash.is_some() {
        rec.payload_hash = copy_hash;
    }
    fp(ctx, "ld.trash.after_move")?;
    if let Some(id) = id {
        // The sidecar's content is in the journal. Restore rebuilds it.
        remove_quietly(&sh.fs, &sidecar_path(&id));
    }
    rec.state = State::Trashed;
    write_record(sh, &dir, &rec)?;
    fp(ctx, "ld.trash.after_commit")?;
    Ok(TrashOutcome {
        trash: TrashRef(name.into_bytes()),
    })
}

/// Classifies one entry of `.pcs-trash/` for listing and purge.
fn describe(sh: &Shared, name: &str) -> TrashItem {
    let path = trash_root().join(name);
    let trash = TrashRef(name.as_bytes().to_vec());
    let md = sh.fs.stat(&path);
    if !md.as_ref().map(|m| m.is_dir()).unwrap_or(false) {
        // A stray file or link inside the trash folder: an orphan, never removed automatically.
        return TrashItem {
            trash,
            state: TrashItemState::Damaged,
            original_locator: None,
            size: md.ok().filter(|m| m.is_file()).map(|m| m.len),
            payload_hash: None,
            trashed_at: None,
        };
    }
    let payload_size = sh
        .fs
        .stat(&path.join(PAYLOAD_FILE))
        .ok()
        .filter(|m| m.is_file())
        .map(|m| m.len);
    match read_record(sh, &path, name) {
        Some(r)
            if r.state == State::Trashed
                && payload_size == Some(r.size)
                && r.root_id == sh.root_id =>
        {
            TrashItem {
                trash,
                state: TrashItemState::Trashed,
                original_locator: Some(r.original),
                size: Some(r.size),
                payload_hash: r.payload_hash,
                trashed_at: Some(r.trashed_at),
            }
        }
        Some(r) => TrashItem {
            trash,
            state: TrashItemState::Damaged,
            original_locator: Some(r.original),
            size: payload_size,
            payload_hash: None,
            trashed_at: Some(r.trashed_at),
        },
        None => TrashItem {
            trash,
            state: TrashItemState::Damaged,
            original_locator: None,
            size: payload_size,
            payload_hash: None,
            trashed_at: None,
        },
    }
}

fn trash_entries(sh: &Shared) -> PResult<Vec<String>> {
    let mut names = Vec::new();
    for e in sh.fs.read_dir(&trash_root()).map_err(io_err)? {
        // Names that are not valid Unicode cannot be referenced; they are left alone.
        let Ok(name) = e.name.into_string() else {
            continue;
        };
        if name != RESERVED_MARKER && name != README {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

pub(crate) fn list_trash_blocking(sh: &Shared, ctx: &OpContext) -> PResult<Vec<TrashItem>> {
    ctx.check_cancel()?;
    Ok(trash_entries(sh)?.iter().map(|n| describe(sh, n)).collect())
}

fn check_root_kind(sh: &Shared, loc: &ProviderLocator) -> PResult<()> {
    match (Locator::decode(loc)?, sh.kind) {
        (Locator::Managed(_), RootKind::Managed)
        | (Locator::UserFile(_), RootKind::UserDirectory) => Ok(()),
        _ => Err(ProviderError::InvalidLocator(
            "locator kind does not match this root".into(),
        )),
    }
}

fn restore_part(target: &Path) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(RESTORE_PART_SUFFIX);
    target.with_file_name(name)
}

pub(crate) fn restore_blocking(
    sh: &Shared,
    req: RestoreRequest,
    ctx: &OpContext,
) -> PResult<RestoreOutcome> {
    ctx.check_cancel()?;
    let name = parse_ref(&req.trash)?;
    let dir = trash_root().join(&name);
    if !sh.fs.stat(&dir).map(|m| m.is_dir()).unwrap_or(false) {
        return Err(ProviderError::NotFound);
    }
    let payload = dir.join(PAYLOAD_FILE);
    let healthy = describe(sh, &name).state == TrashItemState::Trashed;
    let rec = if healthy {
        read_record(sh, &dir, &name)
    } else {
        None
    };
    let target_loc = match (&rec, req.alternative) {
        (_, Some(alt)) => alt,
        (Some(r), None) => r.original.clone(),
        (None, None) => {
            return Err(ProviderError::Permanent(
                "damaged trash item: restore needs an explicit target".into(),
            ))
        }
    };
    check_root_kind(sh, &target_loc)?;
    let target = locator_path(sh, &target_loc)?;
    let target_id = managed_id(&target_loc);
    if sh.fs.exists(&target) || target_id.is_some_and(|id| sh.fs.exists(&sidecar_path(&id))) {
        // Never overwrite (condition 3). Both files stay unchanged.
        return Err(ProviderError::Collision(
            "the restore target is occupied".into(),
        ));
    }
    if !is_present(sh, &payload) {
        return Err(ProviderError::Permanent(
            "the trash item has no payload".into(),
        ));
    }
    let mut rec = rec;
    if let Some(r) = rec.as_mut() {
        r.state = State::Restoring;
        r.restore_target = Some(target_loc.clone());
        write_record(sh, &dir, r)?;
    }
    let sidecar = target_id.zip(rec.as_ref().and_then(|r| r.sidecar.clone()));
    let mut sidecar_written: Option<FileId> = None;
    let moved = (|| {
        fp(ctx, "ld.restore.after_journal")?;
        if let Some(parent) = target.parent() {
            // Condition 3: missing parent directories of the original path are recreated.
            sh.fs.create_dir_all(parent).map_err(io_err)?;
        }
        if let Some((id, s)) = &sidecar {
            sidecar_written = Some(write_sidecar(sh, id, s)?);
        }
        fp(ctx, "ld.restore.after_sidecar")?;
        move_file(
            sh,
            &payload,
            &target,
            &restore_part(&target),
            ctx,
            &mut || Ok(()),
        )
    })();
    match moved {
        Ok(_) => {}
        Err(ProviderError::SimulatedCrash(p)) => return Err(ProviderError::SimulatedCrash(p)),
        Err(e) if is_present(sh, &payload) => {
            // `move_file` guarantees that an error leaves the payload in place and never touches
            // an existing target, which may now be another process's file. Nothing was restored:
            // undo the sidecar this restore wrote and return the journal to TRASHED. The target is
            // never removed here.
            if let (Some(written), Some((id, _))) = (&sidecar_written, &sidecar) {
                rollback_published(sh, &sidecar_path(id), written);
            }
            if let Some(r) = rec.as_mut() {
                r.state = State::Trashed;
                r.restore_target = None;
                write_record(sh, &dir, r)?;
            }
            return Err(e);
        }
        // The payload is gone (for example removed by someone else mid-restore): the journal
        // stays `RESTORING` and recovery reconciles it at the next open.
        Err(e) => return Err(e),
    }
    fp(ctx, "ld.restore.after_move")?;
    if let Some(r) = rec.as_mut() {
        r.state = State::Restored;
        write_record(sh, &dir, r)?;
    }
    fp(ctx, "ld.restore.after_restored")?;
    remove_item_dir(sh, &dir)?;
    Ok(RestoreOutcome {
        locator: target_loc,
    })
}

pub(crate) fn purge_blocking(
    sh: &Shared,
    c: PurgeConfirmation,
    ctx: &OpContext,
) -> PResult<PurgeOutcome> {
    ctx.check_cancel()?;
    let name = parse_ref(&c.trash)?;
    let path = trash_root().join(&name);
    let md = match sh.fs.stat(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(PurgeOutcome::AlreadyAbsent),
        Err(e) => return Err(io_err(e)),
    };
    let item = describe(sh, &name);
    if item.state == TrashItemState::Damaged
        && c.confirmed != Confirmation::ConfirmedIncludingLastCopy
    {
        // PCS cannot prove another copy exists (local-disk-provider.md section 5.4).
        return Err(ProviderError::Permanent(
            "damaged or orphan trash item: purge needs ConfirmedIncludingLastCopy".into(),
        ));
    }
    if !md.is_dir() {
        sh.fs.remove_file(&path).map_err(io_err)?;
        return Ok(PurgeOutcome::Purged);
    }
    if let Some(mut r) = read_record(sh, &path, &name) {
        r.state = State::Purging;
        write_record(sh, &path, &r)?;
    }
    fp(ctx, "ld.purge.after_journal")?;
    remove_item_dir(sh, &path)?;
    Ok(PurgeOutcome::Purged)
}

/// Resumes or rolls back interrupted trash operations (local-disk-provider.md section 5.5).
pub(crate) fn recover_trash(sh: &Shared, r: &mut RecoveryReport) -> PResult<()> {
    let ctx = OpContext::new("recovery", "recovery");
    for name in trash_entries(sh)? {
        let dir = trash_root().join(&name);
        if !sh.fs.stat(&dir).map(|m| m.is_dir()).unwrap_or(false) {
            r.trash_notes
                .push(format!("orphan trash entry kept: {name}"));
            continue;
        }
        match read_record(sh, &dir, &name) {
            None => recover_without_journal(sh, &dir, &name, r),
            Some(rec) if rec.root_id != sh.root_id => {
                r.trash_notes.push(format!(
                    "item written by another root kept untouched: {name}"
                ));
            }
            Some(rec) => {
                let note = recover_item(sh, &dir, rec, &ctx)
                    .unwrap_or_else(|e| format!("could not recover ({e}), kept"));
                if !note.is_empty() {
                    r.trash_notes.push(format!("{note}: {name}"));
                }
            }
        }
    }
    Ok(())
}

fn recover_without_journal(sh: &Shared, dir: &Path, name: &str, r: &mut RecoveryReport) {
    let has_payload =
        sh.fs.exists(&dir.join(PAYLOAD_FILE)) || sh.fs.exists(&dir.join(PAYLOAD_PART));
    if !has_payload && !sh.fs.exists(&dir.join(META_FILE)) {
        // Crashed before the first journal write: only PCS files can be inside.
        remove_quietly(&sh.fs, &dir.join(META_PART));
        if sh.fs.remove_dir(dir).is_ok() {
            r.trash_notes
                .push(format!("removed unfinished trash slot: {name}"));
            return;
        }
    }
    r.trash_notes.push(format!(
        "damaged trash item (no readable metadata) kept: {name}"
    ));
}

fn mark(sh: &Shared, dir: &Path, rec: &mut Record, state: State) -> PResult<()> {
    rec.state = state;
    write_record(sh, dir, rec)
}

fn remove_original_sidecar(sh: &Shared, loc: &ProviderLocator) {
    if let Some(id) = managed_id(loc) {
        remove_quietly(&sh.fs, &sidecar_path(&id));
    }
}

/// Returns a short note for the recovery report, or "" when nothing needed doing.
fn recover_item(sh: &Shared, dir: &Path, mut rec: Record, ctx: &OpContext) -> PResult<String> {
    remove_quietly(&sh.fs, &dir.join(META_PART));
    let payload = dir.join(PAYLOAD_FILE);
    match rec.state {
        State::Trashed | State::Damaged => Ok(String::new()),
        State::Purging => {
            remove_item_dir(sh, dir)?;
            Ok("finished interrupted purge".into())
        }
        State::Preparing => {
            let original = locator_path(sh, &rec.original)?;
            let had_part = sh.fs.exists(&dir.join(PAYLOAD_PART));
            remove_quietly(&sh.fs, &dir.join(PAYLOAD_PART));
            match (is_present(sh, &payload), is_present(sh, &original)) {
                (false, true) => {
                    remove_item_dir(sh, dir)?;
                    Ok(if had_part {
                        "rolled back interrupted trash copy, original untouched".into()
                    } else {
                        "rolled back interrupted trash, original untouched".into()
                    })
                }
                (true, false) => {
                    remove_original_sidecar(sh, &rec.original);
                    mark(sh, dir, &mut rec, State::Trashed)?;
                    Ok("completed interrupted trash".into())
                }
                (true, true) => {
                    if hash_file(sh, &payload, ctx)? == hash_file(sh, &original, ctx)? {
                        sh.fs.remove_file(&original).map_err(io_err)?;
                        remove_original_sidecar(sh, &rec.original);
                        mark(sh, dir, &mut rec, State::Trashed)?;
                        Ok("completed interrupted trash copy".into())
                    } else {
                        mark(sh, dir, &mut rec, State::Damaged)?;
                        Ok(
                            "trash copy differs from the original, both kept, marked damaged"
                                .into(),
                        )
                    }
                }
                (false, false) => {
                    mark(sh, dir, &mut rec, State::Damaged)?;
                    Ok("payload and original both missing, marked damaged".into())
                }
            }
        }
        State::Restoring => {
            let Some(target_loc) = rec.restore_target.clone() else {
                mark(sh, dir, &mut rec, State::Damaged)?;
                return Ok("restore journal without target, marked damaged".into());
            };
            let target = locator_path(sh, &target_loc)?;
            remove_quietly(&sh.fs, &restore_part(&target));
            match (is_present(sh, &payload), is_present(sh, &target)) {
                (true, false) => {
                    rec.restore_target = None;
                    mark(sh, dir, &mut rec, State::Trashed)?;
                    Ok("rolled back interrupted restore".into())
                }
                (false, true) => {
                    remove_item_dir(sh, dir)?;
                    Ok("finished interrupted restore".into())
                }
                (true, true) => {
                    if hash_file(sh, &payload, ctx)? == hash_file(sh, &target, ctx)? {
                        remove_item_dir(sh, dir)?;
                        Ok("finished interrupted restore copy".into())
                    } else {
                        mark(sh, dir, &mut rec, State::Damaged)?;
                        Ok(
                            "restore target differs from the payload, both kept, marked damaged"
                                .into(),
                        )
                    }
                }
                (false, false) => {
                    mark(sh, dir, &mut rec, State::Damaged)?;
                    Ok("payload and restore target both missing, marked damaged".into())
                }
            }
        }
        State::Restored => {
            let target = rec
                .restore_target
                .as_ref()
                .map(|t| locator_path(sh, t))
                .transpose()?;
            let restored_ok = target
                .as_ref()
                .and_then(|t| sh.fs.stat(t).ok())
                .is_some_and(|m| m.is_file() && m.len == rec.size);
            if restored_ok {
                remove_item_dir(sh, dir)?;
                Ok("removed finished restore journal".into())
            } else {
                mark(sh, dir, &mut rec, State::Damaged)?;
                Ok("restored file not found at its target, marked damaged".into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec() -> Record {
        Record {
            trash_id: "abc-1".into(),
            root_id: [4; 16],
            state: State::Trashed,
            method: Method::Copy,
            original: Locator::UserFile("Docs/a=b%c\nd.txt".into()).encode(),
            size: 42,
            payload_hash: Some(Sha256Digest([7; 32])),
            trashed_at: 1_700_000_000_123,
            restore_target: Some(Locator::UserFile("x/y".into()).encode()),
            sidecar: None,
        }
    }

    #[test]
    fn journal_round_trip_and_damage_detection() {
        let mut r = rec();
        let text = serialize("test", &r);
        let back = parse_record(&text).unwrap();
        assert_eq!(back.trash_id, r.trash_id);
        assert_eq!(back.original, r.original, "escaped path round-trips");
        assert_eq!(back.state, State::Trashed);
        assert_eq!(back.method, Method::Copy);
        assert_eq!(back.size, 42);
        assert_eq!(back.payload_hash, r.payload_hash);
        assert_eq!(back.trashed_at, r.trashed_at);
        assert_eq!(back.restore_target, r.restore_target);
        assert!(back.sidecar.is_none());

        // A managed object's sidecar fields survive the journal.
        r.original = Locator::Managed([3; 16]).encode();
        r.sidecar = Some(Sidecar {
            marker: "mk".into(),
            size: 42,
            payload_hash: Sha256Digest([7; 32]),
            hints: Some(ObjectHints {
                asset_id: AssetId::from_bytes([9; 16]),
                asset_version: 2,
                name: "Caf\u{e9}.jpg".into(),
            }),
        });
        let back = parse_record(&serialize("test", &r)).unwrap();
        let s = back.sidecar.unwrap();
        assert_eq!(s.marker, "mk");
        assert_eq!(s.hints.unwrap().name, "Caf\u{e9}.jpg");

        // Damage: unknown state, truncated file, unknown key.
        assert!(parse_record(&text.replace("TRASHED", "NONSENSE")).is_none());
        assert!(parse_record(&text[..text.len() / 2]).is_none());
        assert!(parse_record(&format!("{text}evil=1\n")).is_none());
    }

    #[test]
    fn trash_refs_cannot_escape_the_trash_folder() {
        for bad in [
            &b""[..],
            b"..",
            b"a/b",
            b"a\\b",
            b"PCS-RESERVED.pcs",
            b"README.txt",
            b"\xff",
            b"c:x",
        ] {
            assert!(parse_ref(&TrashRef(bad.to_vec())).is_err(), "{bad:?}");
        }
        assert_eq!(
            parse_ref(&TrashRef(b"0011-17".to_vec())).unwrap(),
            "0011-17"
        );
    }

    #[test]
    fn hex_helpers() {
        assert_eq!(unhex("00ff10"), Some(vec![0, 255, 16]));
        assert_eq!(unhex("0"), None);
        assert_eq!(unhex("zz"), None);
    }
}
