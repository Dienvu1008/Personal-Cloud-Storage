//! Import from a user-selected directory (O-2, D-1, D-3, D-4; local-disk-provider.md section 7).
//!
//! Narrow on purpose: this module is the import use case only. It is not an application facade.
//! It uses ports only (no infrastructure, no UI) and never modifies, moves or writes a source file.
//!
//! - Every catalog write for one file happens in one transaction (INV-12). Provider calls (hashing)
//!   happen before the transaction, never inside it.
//! - Idempotency rests on the unique index (provider_id, locator). A concurrent import that wins the
//!   race makes our insert fail with `Duplicate`; the transaction rolls back and the existing row is
//!   reloaded and reconciled. A second mapping for the same location is never created (D-3).
//! - Name collisions (C-4, O-1) create no entry. The asset and storage object are still recorded and
//!   a `NAME_COLLISION` conflict is opened. Nothing is renamed, merged or overwritten.
//! - Rescans (D-4): `Fast` compares the recorded file-system metadata and re-hashes only when it
//!   changed. Matching metadata does NOT prove matching content and is reported separately.
//!   `Deep` re-hashes every known file and records the verification result.
use pcs_domain::catalog::{FileAsset, FileEntry, Folder};
use pcs_domain::conflict::Conflict;
use pcs_domain::enums::{
    AssetStatus, CasePolicy, ConflictKind, ConflictState, EntryKind, ObjectState, Verification,
};
use pcs_domain::names::{classify_collision, name_key, prepare_name};
use pcs_domain::storage::{ProviderLocator, SourceFingerprint, SourceState, StorageObject};
use pcs_domain::{
    AssetId, ConflictId, EntryId, FolderId, OwnerId, ProviderId, Sha256Digest, StorageObjectId,
};
use pcs_ports::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Logical MIME type for imported files. Content sniffing is not part of M2.
pub const IMPORT_MIME: &str = "application/octet-stream";

/// Failpoint reached after each file's transaction committed (I-8).
pub const FP_AFTER_FILE: &str = "import.after_file_commit";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RescanMode {
    /// Re-hash a known file only when its recorded metadata changed. Default.
    Fast,
    /// Re-hash every known file and record the content-verification result.
    Deep,
}

/// Where imported files go: the configured provider instance (not just its type) and a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImportTarget {
    pub owner: OwnerId,
    pub provider: ProviderId,
    pub folder: FolderId,
}

/// The ports the import needs.
pub struct ImportDeps<'a> {
    pub store: &'a dyn Store,
    pub scanner: &'a dyn DirectoryScan,
    pub provider: &'a dyn StorageProvider,
    pub clock: &'a dyn Clock,
    pub ids: &'a dyn IdGenerator,
    pub failpoints: Arc<dyn Failpoints>,
    /// Scan page size. Memory use grows with it, not with the size of the tree.
    pub page_size: usize,
}

impl std::fmt::Debug for ImportDeps<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImportDeps")
            .field("page_size", &self.page_size)
            .finish_non_exhaustive()
    }
}

/// A per-file problem. The import continued with the next file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportIssue {
    /// Path below the import root (never absolute).
    pub path: String,
    pub message: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub folders_created: usize,
    /// New files recorded (asset, storage object and, when placeable, an entry).
    pub imported: usize,
    /// New files recorded without an entry: name collision, invalid logical name, or a parent
    /// folder that could not be placed. Each is tracked by its asset and storage object.
    pub unplaced: usize,
    /// Known files whose recorded metadata matched (fast mode). Content was NOT re-verified.
    pub metadata_unchanged: usize,
    /// Known files whose content was re-hashed and matched the recorded hash.
    pub content_verified: usize,
    /// Known files whose content no longer matches (a `LOCAL_MODIFIED` conflict is open).
    pub local_modified: usize,
    /// `NAME_COLLISION` conflicts opened by this run (files and folders).
    pub name_collisions: usize,
    /// Files another import recorded first (uniqueness conflict reconciled, D-3).
    pub reconciled_duplicates: usize,
    /// Known objects not in the `PRESENT` state (for example trashed). Left unchanged.
    pub known_not_present: usize,
    pub skipped: Vec<SkippedItem>,
    pub issues: Vec<ImportIssue>,
}

impl ImportReport {
    /// Known files seen by this run, whatever the outcome.
    pub fn known(&self) -> usize {
        self.metadata_unchanged
            + self.content_verified
            + self.local_modified
            + self.reconciled_duplicates
            + self.known_not_present
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportError {
    /// The catalog failed. Committed files stay committed; a rerun continues idempotently.
    Repo(RepoError),
    /// The scan itself failed (for example the root became unreadable) or was cancelled.
    Scan(ProviderError),
    /// The target owner, folder or provider does not exist.
    InvalidTarget(&'static str),
    /// A failpoint simulated process death (tests only).
    Crash(&'static str),
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Repo(e) => write!(f, "catalog error: {e}"),
            Self::Scan(e) => write!(f, "scan failed: {e}"),
            Self::InvalidTarget(w) => write!(f, "invalid import target: {w}"),
            Self::Crash(p) => write!(f, "simulated crash at {p}"),
        }
    }
}
impl std::error::Error for ImportError {}
impl From<RepoError> for ImportError {
    fn from(e: RepoError) -> Self {
        Self::Repo(e)
    }
}

/// Error type inside one file's transaction.
enum TxError {
    Repo(RepoError),
    /// The (provider, locator) row already exists: another import recorded it first.
    LocatorTaken,
}
impl From<RepoError> for TxError {
    fn from(e: RepoError) -> Self {
        Self::Repo(e)
    }
}

/// One level of the current directory path (bounded by the tree depth).
struct Level {
    folder: Option<FolderId>,
    /// Logical keys of child folders claimed by physical directories during this run.
    claims: HashMap<String, String>,
}

struct Run<'a, 'b> {
    deps: &'a ImportDeps<'b>,
    target: ImportTarget,
    mode: RescanMode,
    ctx: OpContext,
    policy: CasePolicy,
    root_claims: HashMap<String, String>,
    levels: Vec<Level>,
    open_conflicts: HashSet<(ConflictKind, Option<StorageObjectId>, String)>,
    report: ImportReport,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Imports (or rescans) every file below the scanner's root into `target`.
pub async fn import_directory(
    deps: &ImportDeps<'_>,
    target: ImportTarget,
    mode: RescanMode,
    ctx: OpContext,
) -> Result<ImportReport, ImportError> {
    let (policy, open) = with_read(deps.store, |r| {
        let folder = r
            .get_folder(target.folder)?
            .filter(|f| f.is_live() && f.owner_id == target.owner);
        if folder.is_none() {
            return Ok(Err(ImportError::InvalidTarget("folder")));
        }
        if r.get_provider(target.provider)?.is_none() {
            return Ok(Err(ImportError::InvalidTarget("provider")));
        }
        let open: HashSet<_> = r
            .open_conflicts()?
            .into_iter()
            .map(|c| (c.kind, c.storage_object_id, c.details))
            .collect();
        Ok::<_, RepoError>(Ok((r.case_policy(target.owner)?, open)))
    })??;
    let mut run = Run {
        deps,
        target,
        mode,
        ctx,
        policy,
        root_claims: HashMap::new(),
        levels: Vec::new(),
        open_conflicts: open,
        report: ImportReport::default(),
    };
    let mut cursor = None;
    loop {
        run.ctx.check_cancel().map_err(ImportError::Scan)?;
        let page = deps
            .scanner
            .scan(
                ScanRequest {
                    cursor: cursor.take(),
                    limit: deps.page_size.max(1),
                },
                run.ctx.clone(),
            )
            .await
            .map_err(ImportError::Scan)?;
        run.report.skipped.extend(page.skipped);
        for entry in page.entries {
            run.ctx.check_cancel().map_err(ImportError::Scan)?;
            match entry {
                ScanEntry::Directory { components } => run.directory(&components)?,
                ScanEntry::File(f) => run.file(f).await?,
            }
        }
        match page.next {
            Some(c) => cursor = Some(c),
            None => break,
        }
    }
    Ok(run.report)
}

impl Run<'_, '_> {
    fn now(&self) -> i64 {
        self.deps.clock.now_ms()
    }

    fn issue(&mut self, path: &[String], message: impl Into<String>) {
        self.report.issues.push(ImportIssue {
            path: path.join("/"),
            message: message.into(),
        });
    }

    /// The parent folder of an item at `components` (None when the parent could not be placed).
    fn parent_of(&mut self, components: &[String]) -> Option<FolderId> {
        let depth = components.len();
        self.levels.truncate(depth.saturating_sub(1));
        if depth <= 1 {
            Some(self.target.folder)
        } else {
            self.levels.last().and_then(|l| l.folder)
        }
    }

    fn conflict_is_new(
        &mut self,
        kind: ConflictKind,
        obj: Option<StorageObjectId>,
        details: &str,
    ) -> bool {
        self.open_conflicts.insert((kind, obj, details.to_string()))
    }

    fn directory(&mut self, components: &[String]) -> Result<(), ImportError> {
        let parent = self.parent_of(components);
        let physical = components.last().cloned().unwrap_or_default();
        let folder = match parent {
            None => None,
            Some(parent) => self.place_folder(parent, components, &physical)?,
        };
        self.levels.push(Level {
            folder,
            claims: HashMap::new(),
        });
        Ok(())
    }

    fn place_folder(
        &mut self,
        parent: FolderId,
        components: &[String],
        physical: &str,
    ) -> Result<Option<FolderId>, ImportError> {
        let name = match prepare_name(physical) {
            Ok(n) => n,
            Err(e) => {
                self.issue(components, format!("folder name is not a valid PCS name ({e}); its files are recorded without entries"));
                return Ok(None);
            }
        };
        let key = name_key(&name, self.policy);
        let claims = match self.levels.last_mut() {
            Some(l) if components.len() > 1 => &mut l.claims,
            _ => &mut self.root_claims,
        };
        if let Some(first) = claims.get(&key) {
            if first != physical {
                let reason = classify_collision(first, physical, self.policy)
                    .map(|r| r.as_str())
                    .unwrap_or("KEY");
                let parent_path = components[..components.len() - 1].join("/");
                let details = format!(
                    "folder name collision ({reason}) in '{parent_path}': '{first}' and '{physical}'; the second folder's files are recorded without entries"
                );
                self.open_name_collision(None, None, details)?;
                return Ok(None);
            }
        } else {
            claims.insert(key.clone(), physical.to_string());
        }
        let (owner, now) = (self.target.owner, self.now());
        let new_id = FolderId::from_bytes(self.deps.ids.new_id());
        let policy = self.policy;
        // `Err(name)`: a live entry already has this logical name (a folder and an entry may not
        // share one in the same folder).
        let placed = with_write_rederivable(self.deps.store, |r| {
            if let Some(f) = r.find_child_folder(parent, &key)? {
                return Ok(Ok((f.folder_id, false)));
            }
            if let Some(e) = r.find_live_entry(parent, &key)? {
                return Ok(Err(e.name));
            }
            let f = Folder::new_child(new_id, owner, parent, &name, policy, now)
                .map_err(|e| RepoError::Constraint(e.to_string()))?;
            r.insert_folder(&f)?;
            Ok::<_, RepoError>(Ok((new_id, true)))
        })?;
        match placed {
            Ok((id, created)) => {
                if created {
                    self.report.folders_created += 1;
                }
                Ok(Some(id))
            }
            Err(entry_name) => {
                let parent_path = components[..components.len() - 1].join("/");
                let reason = classify_collision(&entry_name, physical, self.policy)
                    .map(|r| r.as_str())
                    .unwrap_or("KEY");
                let details = format!(
                    "folder name collision ({reason}) in '{parent_path}': existing entry '{entry_name}' and folder '{physical}'; the folder's files are recorded without entries"
                );
                self.open_name_collision(None, None, details)?;
                Ok(None)
            }
        }
    }

    fn open_name_collision(
        &mut self,
        asset: Option<AssetId>,
        obj: Option<StorageObjectId>,
        details: String,
    ) -> Result<(), ImportError> {
        if !self.conflict_is_new(ConflictKind::NameCollision, obj, &details) {
            return Ok(());
        }
        let c = Conflict {
            conflict_id: ConflictId::from_bytes(self.deps.ids.new_id()),
            asset_id: asset,
            storage_object_id: obj,
            provider_id: Some(self.target.provider),
            kind: ConflictKind::NameCollision,
            state: ConflictState::Open,
            detected_at: self.now(),
            resolved_at: None,
            details,
        };
        with_write_rederivable(self.deps.store, |r| r.insert_conflict(&c))?;
        self.report.name_collisions += 1;
        Ok(())
    }

    async fn hash(&mut self, f: &ScannedFile) -> Option<(u64, Sha256Digest)> {
        let r = self
            .deps
            .provider
            .verify(f.locator.clone(), VerifyLevel::Hash, self.ctx.clone())
            .await;
        match r {
            Ok(VerificationReport {
                exists: true,
                size: Some(size),
                payload_hash: Some(h),
                ..
            }) => Some((size, h)),
            Ok(_) => {
                self.issue(&f.components, "file disappeared before it could be read");
                None
            }
            Err(e) => {
                self.issue(&f.components, format!("could not read the file: {e}"));
                None
            }
        }
    }

    async fn file(&mut self, f: ScannedFile) -> Result<(), ImportError> {
        let parent = self.parent_of(&f.components);
        let provider = self.target.provider;
        let known = with_read(self.deps.store, |r| {
            r.find_object_by_locator(provider, &f.locator)
        })?;
        match known {
            Some(obj) => self.rescan_known(obj, &f).await?,
            None => self.import_new(f, parent).await?,
        }
        self.deps
            .failpoints
            .hit(FP_AFTER_FILE)
            .map_err(|c| ImportError::Crash(c.0))
    }

    async fn rescan_known(
        &mut self,
        obj: StorageObject,
        f: &ScannedFile,
    ) -> Result<(), ImportError> {
        if obj.state != ObjectState::Present {
            self.report.known_not_present += 1;
            return Ok(());
        }
        let id = obj.storage_object_id;
        let recorded = with_read(self.deps.store, |r| r.get_source_state(id))?;
        let now = self.now();
        if self.mode == RescanMode::Fast
            && recorded.as_ref().map(|s| &s.fingerprint) == Some(&f.fingerprint)
        {
            // Catalog freshness only: the content was not re-read.
            let mut s = recorded.unwrap_or_else(|| state(id, &f.fingerprint, now));
            s.observed_at = now;
            with_write_rederivable(self.deps.store, |r| r.put_source_state(&s))?;
            self.report.metadata_unchanged += 1;
            return Ok(());
        }
        let Some((size, hash)) = self.hash(f).await else {
            return Ok(());
        };
        let matches = size == obj.size_bytes && hash == obj.plaintext_hash;
        if matches {
            let fp = f.fingerprint.clone();
            with_write_rederivable(self.deps.store, |r| {
                let mut o = r
                    .get_object(id)?
                    .ok_or(RepoError::NotFound("storage object"))?;
                o.record_verification(Verification::VerifiedHash, now)
                    .map_err(|e| RepoError::Constraint(e.to_string()))?;
                r.update_object(&o)?;
                r.put_source_state(&state(id, &fp, now))
            })?;
            self.report.content_verified += 1;
            return Ok(());
        }
        // Content changed. Fast mode changes nothing in the catalog (I-3); deep mode records the
        // failed verification (D-4). Either way one LOCAL_MODIFIED conflict stays open.
        if self.mode == RescanMode::Deep {
            with_write_rederivable(self.deps.store, |r| {
                let mut o = r
                    .get_object(id)?
                    .ok_or(RepoError::NotFound("storage object"))?;
                o.record_verification(Verification::Failed, now)
                    .map_err(|e| RepoError::Constraint(e.to_string()))?;
                r.update_object(&o)
            })?;
        }
        let details = format!(
            "'{}' changed after import: recorded {} bytes, found {} bytes",
            f.components.join("/"),
            obj.size_bytes,
            size
        );
        // One open conflict per object, whatever the details say now.
        let already = self
            .open_conflicts
            .iter()
            .any(|(k, o, _)| *k == ConflictKind::LocalModified && *o == Some(id));
        if !already {
            self.conflict_is_new(ConflictKind::LocalModified, Some(id), &details);
            let c = Conflict {
                conflict_id: ConflictId::from_bytes(self.deps.ids.new_id()),
                asset_id: Some(obj.asset_id),
                storage_object_id: Some(id),
                provider_id: Some(self.target.provider),
                kind: ConflictKind::LocalModified,
                state: ConflictState::Open,
                detected_at: now,
                resolved_at: None,
                details,
            };
            with_write_rederivable(self.deps.store, |r| r.insert_conflict(&c))?;
        }
        self.report.local_modified += 1;
        Ok(())
    }

    async fn import_new(
        &mut self,
        f: ScannedFile,
        parent: Option<FolderId>,
    ) -> Result<(), ImportError> {
        let Some((size, hash)) = self.hash(&f).await else {
            return Ok(());
        };
        if size != f.fingerprint.size {
            self.issue(
                &f.components,
                "file changed while it was being read; the next scan imports it",
            );
            return Ok(());
        }
        let physical = f.components.last().cloned().unwrap_or_default();
        let logical = match prepare_name(&physical) {
            Ok(n) => Some(n),
            Err(e) => {
                self.issue(
                    &f.components,
                    format!("name is not a valid PCS name ({e}); recorded without an entry"),
                );
                None
            }
        };
        let (owner, provider, policy, now) = (
            self.target.owner,
            self.target.provider,
            self.policy,
            self.now(),
        );
        let asset_id = AssetId::from_bytes(self.deps.ids.new_id());
        let object_id = StorageObjectId::from_bytes(self.deps.ids.new_id());
        let entry_id = EntryId::from_bytes(self.deps.ids.new_id());
        let conflict_id = ConflictId::from_bytes(self.deps.ids.new_id());
        let rel = f.components.join("/");
        let locator: ProviderLocator = f.locator.clone();
        let fp = f.fingerprint.clone();
        // Outcome of the transaction: Ok(true) entry created, Ok(false) recorded without an entry.
        let mut collided = false;
        let result = with_write_rederivable(self.deps.store, |r| {
            let mut asset = FileAsset::new(
                asset_id,
                owner,
                &physical,
                IMPORT_MIME,
                size,
                Some(hash),
                now,
            )
            .map_err(|e| RepoError::Constraint(e.to_string()))?;
            asset.status = AssetStatus::Active;
            r.insert_asset(&asset)?;
            let mut obj = StorageObject::new_pending(
                object_id,
                asset_id,
                asset.version,
                provider,
                hash,
                size,
                format!("import:{}", hex(&object_id.as_bytes())),
                now,
            );
            // Unencrypted: the stored bytes are the file, so payload hash = plaintext hash (INV-21).
            obj.mark_stored(locator.clone(), size, hash, now)
                .and_then(|_| obj.record_verification(Verification::VerifiedHash, now))
                .map_err(|e| RepoError::Constraint(e.to_string()))?;
            r.insert_object(&obj).map_err(|e| match e {
                RepoError::Duplicate(_) => TxError::LocatorTaken,
                e => TxError::Repo(e),
            })?;
            r.put_source_state(&state(object_id, &fp, now))?;
            let (Some(folder), Some(name)) = (parent, logical.as_ref()) else {
                return Ok(false);
            };
            // Names are unique among live entries AND folders together (data-model.md 3.6).
            let key = name_key(name, policy);
            let clash = if let Some(existing) = r.find_live_entry(folder, &key)? {
                let existing_raw = r
                    .get_asset(existing.asset_id)?
                    .map(|a| a.original_name)
                    .unwrap_or_else(|| existing.name.clone());
                Some((
                    format!(
                        "entry '{}' (asset {}, original name '{existing_raw}')",
                        existing.name,
                        hex(&existing.asset_id.as_bytes())
                    ),
                    existing_raw,
                ))
            } else {
                r.find_child_folder(folder, &key)?
                    .map(|f| (format!("folder '{}'", f.name), f.name))
            };
            if let Some((what, existing_raw)) = clash {
                let reason = classify_collision(&existing_raw, &physical, policy)
                    .map(|c| c.as_str())
                    .unwrap_or("KEY");
                r.insert_conflict(&Conflict {
                    conflict_id,
                    asset_id: Some(asset_id),
                    storage_object_id: Some(object_id),
                    provider_id: Some(provider),
                    kind: ConflictKind::NameCollision,
                    state: ConflictState::Open,
                    detected_at: now,
                    resolved_at: None,
                    details: format!(
                        "name collision ({reason}): imported file '{rel}' and existing {what}; no entry created for the imported file"
                    ),
                })?;
                collided = true;
                return Ok(false);
            }
            let e = FileEntry::new(
                entry_id,
                owner,
                asset_id,
                folder,
                name,
                EntryKind::Primary,
                policy,
                now,
            )
            .map_err(|e| RepoError::Constraint(e.to_string()))?;
            r.insert_entry(&e)?;
            Ok::<_, TxError>(true)
        });
        match result {
            Ok(true) => self.report.imported += 1,
            Ok(false) => {
                self.report.imported += 1;
                self.report.unplaced += 1;
                if collided {
                    self.report.name_collisions += 1;
                }
            }
            Err(TxError::LocatorTaken) => {
                // Rolled back. Someone else recorded this location: reload and reconcile.
                let existing = with_read(self.deps.store, |r| {
                    r.find_object_by_locator(provider, &f.locator)
                })?;
                match existing {
                    Some(_) => self.report.reconciled_duplicates += 1,
                    None => {
                        return Err(ImportError::Repo(RepoError::Constraint(
                            "uniqueness conflict without an existing row".into(),
                        )))
                    }
                }
            }
            Err(TxError::Repo(e)) => return Err(ImportError::Repo(e)),
        }
        Ok(())
    }
}

fn state(id: StorageObjectId, fp: &SourceFingerprint, now: i64) -> SourceState {
    SourceState {
        storage_object_id: id,
        fingerprint: fp.clone(),
        observed_at: now,
    }
}
