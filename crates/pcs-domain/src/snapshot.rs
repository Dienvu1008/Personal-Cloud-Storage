//! A consistent read of the whole catalog, used by the recovery manifest (ADR-0009).
use crate::catalog::{FileAsset, FileEntry, Folder, Owner};
use crate::security::{ChainEntry, KeyGeneration};
use crate::storage::{Account, StorageObject, StorageProvider};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub owners: Vec<Owner>,
    pub accounts: Vec<Account>,
    pub providers: Vec<StorageProvider>,
    pub folders: Vec<Folder>,
    pub assets: Vec<FileAsset>,
    pub entries: Vec<FileEntry>,
    pub storage_objects: Vec<StorageObject>,
    pub key_generations: Vec<KeyGeneration>,
    pub key_chain: Vec<ChainEntry>,
}
