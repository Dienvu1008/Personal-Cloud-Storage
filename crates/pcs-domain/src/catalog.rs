//! Catalog entities: Owner, Folder, FileAsset (content identity), FileEntry (catalog location).
//! A FileAsset has no folder and no display name (ADR-0014). Folder membership lives only on FileEntry.
//! Logical names are NFC and keyed by the owner's case policy (C-4, O-1).
use crate::enums::{AssetStatus, CasePolicy, EntryKind, EntryStatus};
use crate::names::{extension_of, name_key, prepare_name};
use crate::{AssetId, DomainError, EntryId, FolderId, Millis, OwnerId, Sha256Digest};
use serde::{Deserialize, Serialize};

/// Maximum byte length of a physical (on-disk) name kept in `FileAsset::original_name`.
pub const MAX_ORIGINAL_NAME_BYTES: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Owner {
    pub owner_id: OwnerId,
    pub display_name: String,
    pub created_at: Millis,
    pub updated_at: Millis,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub folder_id: FolderId,
    pub owner_id: OwnerId,
    pub parent_folder_id: Option<FolderId>,
    /// NFC.
    pub name: String,
    /// Comparison key under the owner's case policy.
    pub name_normalized: String,
    pub created_at: Millis,
    pub updated_at: Millis,
    pub deleted_at: Option<Millis>,
    pub revision: u64,
}

impl Folder {
    pub const ROOT_NAME: &'static str = "Personal Storage";

    pub fn new_root(id: FolderId, owner: OwnerId, policy: CasePolicy, now: Millis) -> Self {
        Self {
            folder_id: id,
            owner_id: owner,
            parent_folder_id: None,
            name: Self::ROOT_NAME.into(),
            name_normalized: name_key(Self::ROOT_NAME, policy),
            created_at: now,
            updated_at: now,
            deleted_at: None,
            revision: 1,
        }
    }
    pub fn new_child(
        id: FolderId,
        owner: OwnerId,
        parent: FolderId,
        name: &str,
        policy: CasePolicy,
        now: Millis,
    ) -> Result<Self, DomainError> {
        let name = prepare_name(name)?;
        Ok(Self {
            folder_id: id,
            owner_id: owner,
            parent_folder_id: Some(parent),
            name_normalized: name_key(&name, policy),
            name,
            created_at: now,
            updated_at: now,
            deleted_at: None,
            revision: 1,
        })
    }
    pub fn is_live(&self) -> bool {
        self.deleted_at.is_none()
    }
    pub fn rename(
        &mut self,
        name: &str,
        policy: CasePolicy,
        now: Millis,
    ) -> Result<(), DomainError> {
        let name = prepare_name(name)?;
        self.name_normalized = name_key(&name, policy);
        self.name = name;
        self.touch(now);
        Ok(())
    }
    pub fn touch(&mut self, now: Millis) {
        self.updated_at = now;
        self.revision += 1;
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileAsset {
    pub asset_id: AssetId,
    pub owner_id: OwnerId,
    /// The physical name as found (for example on disk), verbatim. Never normalized (C-4).
    pub original_name: String,
    pub extension: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub plaintext_hash: Option<Sha256Digest>,
    pub version: u32,
    pub status: AssetStatus,
    pub created_at: Millis,
    pub updated_at: Millis,
    pub deleted_at: Option<Millis>,
    pub revision: u64,
}

/// Minimal safety checks for a physical name kept verbatim: non-empty, no separators, no NUL, bounded.
pub fn validate_original_name(name: &str) -> Result<(), DomainError> {
    if name.is_empty() {
        return Err(DomainError::InvalidName("empty"));
    }
    if name.len() > MAX_ORIGINAL_NAME_BYTES {
        return Err(DomainError::InvalidName("too long"));
    }
    if name.contains(['/', '\\', '\0']) {
        return Err(DomainError::InvalidName("contains a path separator or NUL"));
    }
    Ok(())
}

impl FileAsset {
    pub fn new(
        id: AssetId,
        owner: OwnerId,
        original_name: &str,
        mime: &str,
        size: u64,
        hash: Option<Sha256Digest>,
        now: Millis,
    ) -> Result<Self, DomainError> {
        validate_original_name(original_name)?;
        Ok(Self {
            asset_id: id,
            owner_id: owner,
            original_name: original_name.into(),
            extension: extension_of(original_name),
            mime_type: mime.into(),
            size_bytes: size,
            plaintext_hash: hash,
            version: 1,
            status: AssetStatus::Importing,
            created_at: now,
            updated_at: now,
            deleted_at: None,
            revision: 1,
        })
    }
    /// All of its entries were removed from the catalog. Its storage objects are not touched.
    pub fn trash(&mut self, now: Millis) -> Result<(), DomainError> {
        if self.status != AssetStatus::Active {
            return Err(DomainError::IllegalTransition(format!(
                "trash asset from {:?}",
                self.status
            )));
        }
        self.status = AssetStatus::Trashed;
        self.deleted_at = Some(now);
        self.touch(now);
        Ok(())
    }
    pub fn restore(&mut self, now: Millis) -> Result<(), DomainError> {
        if self.status != AssetStatus::Trashed {
            return Err(DomainError::IllegalTransition(format!(
                "restore asset from {:?}",
                self.status
            )));
        }
        self.status = AssetStatus::Active;
        self.deleted_at = None;
        self.touch(now);
        Ok(())
    }
    pub fn touch(&mut self, now: Millis) {
        self.updated_at = now;
        self.revision += 1;
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub entry_id: EntryId,
    pub owner_id: OwnerId,
    pub asset_id: AssetId,
    pub parent_folder_id: FolderId,
    /// NFC.
    pub name: String,
    /// Comparison key under the owner's case policy.
    pub name_normalized: String,
    pub kind: EntryKind,
    pub status: EntryStatus,
    pub created_at: Millis,
    pub updated_at: Millis,
    pub deleted_at: Option<Millis>,
    pub revision: u64,
}

impl FileEntry {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: EntryId,
        owner: OwnerId,
        asset: AssetId,
        parent: FolderId,
        name: &str,
        kind: EntryKind,
        policy: CasePolicy,
        now: Millis,
    ) -> Result<Self, DomainError> {
        let name = prepare_name(name)?;
        Ok(Self {
            entry_id: id,
            owner_id: owner,
            asset_id: asset,
            parent_folder_id: parent,
            name_normalized: name_key(&name, policy),
            name,
            kind,
            status: EntryStatus::Active,
            created_at: now,
            updated_at: now,
            deleted_at: None,
            revision: 1,
        })
    }
    pub fn is_live(&self) -> bool {
        self.status == EntryStatus::Active
    }
    pub fn rename(
        &mut self,
        name: &str,
        policy: CasePolicy,
        now: Millis,
    ) -> Result<(), DomainError> {
        let name = prepare_name(name)?;
        self.name_normalized = name_key(&name, policy);
        self.name = name;
        self.touch(now);
        Ok(())
    }
    pub fn move_to(&mut self, parent: FolderId, now: Millis) {
        self.parent_folder_id = parent;
        self.touch(now);
    }
    /// Logical delete: the entry leaves listings and frees its name. Nothing physical changes.
    pub fn trash(&mut self, now: Millis) -> Result<(), DomainError> {
        if self.status != EntryStatus::Active {
            return Err(DomainError::IllegalTransition(format!(
                "trash entry from {:?}",
                self.status
            )));
        }
        self.status = EntryStatus::Trashed;
        self.deleted_at = Some(now);
        self.touch(now);
        Ok(())
    }
    /// Brings a trashed entry back. The caller has checked that its name is free.
    pub fn restore(&mut self, now: Millis) -> Result<(), DomainError> {
        if self.status != EntryStatus::Trashed {
            return Err(DomainError::IllegalTransition(format!(
                "restore entry from {:?}",
                self.status
            )));
        }
        self.status = EntryStatus::Active;
        self.deleted_at = None;
        self.touch(now);
        Ok(())
    }
    pub fn touch(&mut self, now: Millis) {
        self.updated_at = now;
        self.revision += 1;
    }
}

/// Checks that moving `folder` under `new_parent` does not create a cycle.
/// `ancestors_of_new_parent` is the chain from `new_parent` up to the root, including `new_parent` itself.
pub fn check_no_cycle(
    folder: FolderId,
    ancestors_of_new_parent: &[FolderId],
) -> Result<(), DomainError> {
    if ancestors_of_new_parent.contains(&folder) {
        Err(DomainError::FolderCycle)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;
    const P: CasePolicy = CasePolicy::Insensitive;
    fn fid(n: u128) -> FolderId {
        FolderId::from_uuid(Uuid::from_u128(n))
    }
    fn owner() -> OwnerId {
        OwnerId::from_uuid(Uuid::from_u128(1))
    }
    fn asset(name: &str) -> FileAsset {
        FileAsset::new(
            AssetId::from_uuid(Uuid::from_u128(2)),
            owner(),
            name,
            "text/plain",
            3,
            None,
            10,
        )
        .unwrap()
    }

    #[test]
    fn cycle_detection() {
        assert_eq!(
            check_no_cycle(fid(1), &[fid(3), fid(2), fid(1)]),
            Err(DomainError::FolderCycle)
        );
        assert!(check_no_cycle(fid(9), &[fid(3), fid(2), fid(1)]).is_ok());
    }

    #[test]
    fn asset_has_no_folder_and_entry_validates_names() {
        let a = asset("a.txt");
        assert_eq!(a.extension, "txt");
        let e = FileEntry::new(
            EntryId::from_uuid(Uuid::from_u128(3)),
            owner(),
            a.asset_id,
            fid(4),
            "a.txt",
            EntryKind::Primary,
            P,
            10,
        )
        .unwrap();
        assert!(FileEntry::new(
            EntryId::from_uuid(Uuid::from_u128(5)),
            owner(),
            a.asset_id,
            fid(4),
            "a/b",
            EntryKind::Primary,
            P,
            10
        )
        .is_err());
        assert_eq!(e.name_normalized, "a.txt");
    }

    #[test]
    fn n2_n3_entries_and_folders_store_nfc_on_create_and_rename() {
        let decomposed = "Cafe\u{301}.txt";
        let composed = "Caf\u{e9}.txt";
        let a = asset(decomposed);
        let mut e = FileEntry::new(
            EntryId::from_uuid(Uuid::from_u128(3)),
            owner(),
            a.asset_id,
            fid(4),
            decomposed,
            EntryKind::Primary,
            P,
            10,
        )
        .unwrap();
        assert_eq!(e.name, composed, "entry name stored as NFC");
        e.rename("Re\u{301}sume\u{301}.txt", P, 11).unwrap();
        assert_eq!(e.name, "R\u{e9}sum\u{e9}.txt", "rename stores NFC");
        let mut f = Folder::new_child(fid(7), owner(), fid(4), "Cafe\u{301}", P, 10).unwrap();
        assert_eq!(f.name, "Caf\u{e9}");
        f.rename("STRA\u{1e9e}E", P, 11).unwrap();
        assert_eq!(f.name_normalized, "strasse");
    }

    #[test]
    fn n10_original_physical_name_is_kept_verbatim() {
        // Decomposed, trailing space and leading dot: kept exactly as found on disk.
        for raw in ["Cafe\u{301}.txt", "notes .txt", ".hidden", "x "] {
            assert_eq!(asset(raw).original_name, raw);
        }
        assert!(validate_original_name("a/b").is_err());
        assert!(validate_original_name("a\0b").is_err());
    }
    #[test]
    fn logical_trash_and_restore_only_change_status_and_deletion_time() {
        let mut a = asset("a.txt");
        a.status = AssetStatus::Active;
        let mut e = FileEntry::new(
            EntryId::from_uuid(Uuid::from_u128(3)),
            owner(),
            a.asset_id,
            fid(4),
            "a.txt",
            EntryKind::Primary,
            P,
            10,
        )
        .unwrap();
        let (name, key) = (e.name.clone(), e.name_normalized.clone());
        e.trash(20).unwrap();
        assert_eq!(
            (e.status, e.deleted_at, e.is_live()),
            (EntryStatus::Trashed, Some(20), false)
        );
        assert_eq!(
            (e.name.clone(), e.name_normalized.clone()),
            (name, key),
            "the name is kept"
        );
        assert!(e.trash(21).is_err(), "not twice");
        e.restore(30).unwrap();
        assert_eq!((e.status, e.deleted_at), (EntryStatus::Active, None));
        assert!(e.restore(31).is_err(), "only a trashed entry restores");
        a.trash(40).unwrap();
        assert_eq!((a.status, a.deleted_at), (AssetStatus::Trashed, Some(40)));
        assert!(a.trash(41).is_err());
        a.restore(50).unwrap();
        assert_eq!((a.status, a.deleted_at), (AssetStatus::Active, None));
        assert!(a.restore(51).is_err());
        let mut importing = asset("b.txt");
        assert!(
            importing.trash(1).is_err(),
            "an importing asset is not trashed"
        );
    }
}
