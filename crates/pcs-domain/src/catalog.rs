//! Catalog entities: Owner, Folder, FileAsset (content identity), FileEntry (catalog location).
//! A FileAsset has no folder and no display name (ADR-0014). Folder membership lives only on FileEntry.
use crate::enums::{AssetStatus, EntryKind, EntryStatus};
use crate::names::{extension_of, normalize, validate_name};
use crate::{AssetId, DomainError, EntryId, FolderId, Millis, OwnerId, Sha256Digest};
use serde::{Deserialize, Serialize};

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
    pub name: String,
    pub name_normalized: String,
    pub created_at: Millis,
    pub updated_at: Millis,
    pub deleted_at: Option<Millis>,
    pub revision: u64,
}

impl Folder {
    pub fn new_root(id: FolderId, owner: OwnerId, now: Millis) -> Self {
        Self {
            folder_id: id,
            owner_id: owner,
            parent_folder_id: None,
            name: "Personal Storage".into(),
            name_normalized: normalize("Personal Storage"),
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
        now: Millis,
    ) -> Result<Self, DomainError> {
        validate_name(name)?;
        Ok(Self {
            folder_id: id,
            owner_id: owner,
            parent_folder_id: Some(parent),
            name: name.into(),
            name_normalized: normalize(name),
            created_at: now,
            updated_at: now,
            deleted_at: None,
            revision: 1,
        })
    }
    pub fn is_live(&self) -> bool {
        self.deleted_at.is_none()
    }
    pub fn rename(&mut self, name: &str, now: Millis) -> Result<(), DomainError> {
        validate_name(name)?;
        self.name = name.into();
        self.name_normalized = normalize(name);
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
        validate_name(original_name)?;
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
    pub name: String,
    pub name_normalized: String,
    pub kind: EntryKind,
    pub status: EntryStatus,
    pub created_at: Millis,
    pub updated_at: Millis,
    pub deleted_at: Option<Millis>,
    pub revision: u64,
}

impl FileEntry {
    pub fn new(
        id: EntryId,
        owner: OwnerId,
        asset: AssetId,
        parent: FolderId,
        name: &str,
        kind: EntryKind,
        now: Millis,
    ) -> Result<Self, DomainError> {
        validate_name(name)?;
        Ok(Self {
            entry_id: id,
            owner_id: owner,
            asset_id: asset,
            parent_folder_id: parent,
            name: name.into(),
            name_normalized: normalize(name),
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
    pub fn rename(&mut self, name: &str, now: Millis) -> Result<(), DomainError> {
        validate_name(name)?;
        self.name = name.into();
        self.name_normalized = normalize(name);
        self.touch(now);
        Ok(())
    }
    pub fn move_to(&mut self, parent: FolderId, now: Millis) {
        self.parent_folder_id = parent;
        self.touch(now);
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
    fn fid(n: u128) -> FolderId {
        FolderId::from_uuid(Uuid::from_u128(n))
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
        let owner = OwnerId::from_uuid(Uuid::from_u128(1));
        let a = FileAsset::new(
            AssetId::from_uuid(Uuid::from_u128(2)),
            owner,
            "a.txt",
            "text/plain",
            3,
            None,
            10,
        )
        .unwrap();
        assert_eq!(a.extension, "txt");
        let e = FileEntry::new(
            EntryId::from_uuid(Uuid::from_u128(3)),
            owner,
            a.asset_id,
            fid(4),
            "a.txt",
            EntryKind::Primary,
            10,
        )
        .unwrap();
        assert!(FileEntry::new(
            EntryId::from_uuid(Uuid::from_u128(5)),
            owner,
            a.asset_id,
            fid(4),
            "a/b",
            EntryKind::Primary,
            10
        )
        .is_err());
        assert_eq!(e.name_normalized, "a.txt");
    }
}
