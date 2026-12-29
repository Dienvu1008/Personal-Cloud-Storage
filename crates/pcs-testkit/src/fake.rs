//! In-memory provider with scripted faults (AT-3). No timers, no runtime.
//!
//! Its `payload_hash` values are a deterministic 256-bit FNV-style digest, NOT SHA-256: the fake has
//! no SHA-256 implementation available (sha2 is approved for pcs-infra-localdisk only). Contract tests
//! only compare hashes for equality.
use crate::exec::Gate;
use pcs_domain::delete::Confirmation;
use pcs_domain::enums::ProviderType;
use pcs_domain::storage::ProviderLocator;
use pcs_domain::Sha256Digest;
use pcs_ports::*;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;

/// A scripted fault consumed by the next matching call.
#[derive(Clone, Debug)]
pub enum FakeFault {
    FailNextPut(ProviderError),
    /// Return `Unknown` and do NOT store the object.
    NextPutUnknownNotStored,
    /// Return `Unknown` but DO store the object (the dangerous case for blind retries).
    NextPutUnknownButStored,
    FailNextGet(ProviderError),
    FailNextVerify(ProviderError),
    /// The next hash verification reports a hash that does not match the stored bytes.
    NextVerifyWrongHash,
    FailNextTrash(ProviderError),
    FailNextRestore(ProviderError),
    FailNextPurge(ProviderError),
}

#[derive(Clone, Debug)]
struct FakeObject {
    bytes: Vec<u8>,
    marker: String,
    hints: Option<ObjectHints>,
}

#[derive(Debug, Default)]
struct FakeState {
    objects: BTreeMap<[u8; 16], FakeObject>,
    trash: BTreeMap<Vec<u8>, ([u8; 16], FakeObject)>,
    calls: Vec<&'static str>,
    trash_seq: u64,
}

/// In-memory provider.
#[derive(Debug)]
pub struct FakeProvider {
    state: Mutex<FakeState>,
    faults: Mutex<VecDeque<FakeFault>>,
    put_gate: Mutex<Option<Gate>>,
    max_object_size: Mutex<Option<u64>>,
}

impl Default for FakeProvider {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            faults: Mutex::default(),
            put_gate: Mutex::default(),
            // A small limit by default, so size-limit tests need no large files.
            max_object_size: Mutex::new(Some(64 * 1024 * 1024)),
        }
    }
}

pub fn fake_digest(bytes: &[u8]) -> Sha256Digest {
    let mut out = [0u8; 32];
    for (lane, chunk) in out.chunks_mut(8).enumerate() {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ (lane as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        for b in bytes {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h ^= bytes.len() as u64;
        chunk.copy_from_slice(&h.to_be_bytes());
    }
    Sha256Digest(out)
}

fn locator_of(id: [u8; 16]) -> ProviderLocator {
    let mut v = b"FK".to_vec();
    v.extend_from_slice(&id);
    ProviderLocator(v)
}

fn id_of(loc: &ProviderLocator) -> PResult<[u8; 16]> {
    if loc.0.len() == 18 && &loc.0[..2] == b"FK" {
        let mut id = [0u8; 16];
        id.copy_from_slice(&loc.0[2..]);
        Ok(id)
    } else {
        Err(ProviderError::InvalidLocator("not a fake locator".into()))
    }
}

impl FakeProvider {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn push_fault(&self, f: FakeFault) {
        self.faults
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(f);
    }
    /// `put` waits on this gate (after its first cancellation check) before storing.
    pub fn set_put_gate(&self, gate: Gate) {
        *self.put_gate.lock().unwrap_or_else(|e| e.into_inner()) = Some(gate);
    }
    /// The size limit the provider reports and enforces (`None` = unknown, not enforced).
    pub fn set_max_object_size(&self, limit: Option<u64>) {
        *self
            .max_object_size
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = limit;
    }
    /// Simulates deletion outside PCS: the object vanishes without a trash entry.
    pub fn forget_object(&self, locator: &ProviderLocator) -> bool {
        match id_of(locator) {
            Ok(id) => self
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .objects
                .remove(&id)
                .is_some(),
            Err(_) => false,
        }
    }
    /// Simulates silent damage: flips one byte of the stored object (not its recorded marker).
    pub fn corrupt_object(&self, locator: &ProviderLocator) -> bool {
        let Ok(id) = id_of(locator) else { return false };
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match s.objects.get_mut(&id) {
            Some(o) if !o.bytes.is_empty() => {
                o.bytes[0] ^= 0xFF;
                true
            }
            _ => false,
        }
    }
    /// Names of the operations called so far, in order.
    pub fn calls(&self) -> Vec<&'static str> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .calls
            .clone()
    }
    pub fn object_count(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .objects
            .len()
    }
    fn record(&self, name: &'static str) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .calls
            .push(name);
    }
    fn take_fault(&self, pred: impl Fn(&FakeFault) -> bool) -> Option<FakeFault> {
        let mut q = self.faults.lock().unwrap_or_else(|e| e.into_inner());
        let pos = q.iter().position(pred)?;
        q.remove(pos)
    }
    fn meta(id: [u8; 16], o: &FakeObject) -> ProviderObjectMetadata {
        ProviderObjectMetadata {
            locator: locator_of(id),
            size: o.bytes.len() as u64,
            marker: Some(o.marker.clone()),
            hints: o.hints.clone(),
            is_envelope: o.bytes.starts_with(b"PCSE"),
        }
    }
}

impl StorageProvider for FakeProvider {
    fn descriptor(&self) -> ProviderDescriptor {
        ProviderDescriptor {
            provider_type: ProviderType::LocalDisk,
            locator_version: 1,
            kind: "fake",
        }
    }
    fn validate_locator(&self, locator: &ProviderLocator) -> PResult<()> {
        id_of(locator).map(|_| ())
    }
    fn capabilities(&self) -> BoxFuture<'_, PResult<ProviderCapabilities>> {
        Box::pin(async move {
            Ok(ProviderCapabilities {
                put: true,
                max_object_size: *self
                    .max_object_size
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()),
                range_get: false,
                resumable_put: false,
                resumable_get: false,
                trash: true,
                list_objects: true,
                find_by_marker: true,
                provider_content_hash: None,
                free_space: None,
            })
        })
    }
    fn list_objects(
        &self,
        req: ListRequest,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<ProviderPage>> {
        Box::pin(async move {
            ctx.check_cancel()?;
            self.record("list_objects");
            let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let after: Option<[u8; 16]> = match &req.cursor {
                Some(c) => Some(
                    parse_cursor(&c.0)
                        .ok_or_else(|| ProviderError::Permanent("invalid cursor".into()))?,
                ),
                None => None,
            };
            let items: Vec<_> = s
                .objects
                .iter()
                .filter(|(k, _)| after.is_none_or(|a| **k > a))
                .take(req.limit.max(1))
                .map(|(k, o)| Self::meta(*k, o))
                .collect();
            let next = if items.len() == req.limit.max(1) {
                items.last().map(|m| ProviderCursor(hex(&m.locator.0[2..])))
            } else {
                None
            };
            Ok(ProviderPage { items, next })
        })
    }
    fn object_metadata(
        &self,
        locator: ProviderLocator,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<ProviderObjectMetadata>> {
        Box::pin(async move {
            ctx.check_cancel()?;
            self.record("object_metadata");
            let id = id_of(&locator)?;
            let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            s.objects
                .get(&id)
                .map(|o| Self::meta(id, o))
                .ok_or(ProviderError::NotFound)
        })
    }
    fn find_by_marker(
        &self,
        marker: String,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<Vec<ProviderObjectMetadata>>> {
        Box::pin(async move {
            ctx.check_cancel()?;
            self.record("find_by_marker");
            let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            Ok(s.objects
                .iter()
                .filter(|(_, o)| o.marker == marker)
                .map(|(k, o)| Self::meta(*k, o))
                .collect())
        })
    }
    fn put(&self, req: PutRequest, ctx: OpContext) -> BoxFuture<'_, PResult<PutOutcome>> {
        Box::pin(async move {
            ctx.check_cancel()?;
            self.record("put");
            if req.resume.is_some() {
                return Err(ProviderError::Unsupported("resume"));
            }
            let limit = *self
                .max_object_size
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(limit) = limit.filter(|l| req.expected_size > *l) {
                return Err(ProviderError::TooLarge {
                    size: req.expected_size,
                    limit,
                });
            }
            let gate = self
                .put_gate
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            if let Some(g) = gate {
                g.wait().await;
            }
            ctx.check_cancel()?;
            let bytes =
                std::fs::read(&req.source_path).map_err(|e| ProviderError::Io(e.to_string()))?;
            if bytes.len() as u64 != req.expected_size {
                return Err(ProviderError::Permanent(
                    "source size differs from expected size".into(),
                ));
            }
            let fault = self.take_fault(|f| {
                matches!(
                    f,
                    FakeFault::FailNextPut(_)
                        | FakeFault::NextPutUnknownNotStored
                        | FakeFault::NextPutUnknownButStored
                )
            });
            if let Some(FakeFault::FailNextPut(e)) = fault {
                return Err(e);
            }
            if matches!(fault, Some(FakeFault::NextPutUnknownNotStored)) {
                return Ok(PutOutcome::Unknown);
            }
            let id = req.object_id.as_bytes();
            let digest = fake_digest(&bytes);
            let size = bytes.len() as u64;
            {
                let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if s.objects.contains_key(&id) {
                    return Err(ProviderError::Collision("object id already stored".into()));
                }
                s.objects.insert(
                    id,
                    FakeObject {
                        bytes,
                        marker: req.marker,
                        hints: req.hints,
                    },
                );
            }
            if matches!(fault, Some(FakeFault::NextPutUnknownButStored)) {
                return Ok(PutOutcome::Unknown);
            }
            Ok(PutOutcome::Stored {
                locator: locator_of(id),
                stored_size: size,
                payload_hash: digest,
            })
        })
    }
    fn get(&self, req: GetRequest, ctx: OpContext) -> BoxFuture<'_, PResult<GetOutcome>> {
        Box::pin(async move {
            ctx.check_cancel()?;
            self.record("get");
            if let Some(FakeFault::FailNextGet(e)) =
                self.take_fault(|f| matches!(f, FakeFault::FailNextGet(_)))
            {
                return Err(e);
            }
            let id = id_of(&req.locator)?;
            let bytes = {
                let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
                s.objects
                    .get(&id)
                    .map(|o| o.bytes.clone())
                    .ok_or(ProviderError::NotFound)?
            };
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&req.temp_path)
                .map_err(|e| ProviderError::Collision(e.to_string()))?;
            std::io::Write::write_all(&mut f, &bytes)
                .map_err(|e| ProviderError::Io(e.to_string()))?;
            Ok(GetOutcome {
                size: bytes.len() as u64,
                payload_hash: fake_digest(&bytes),
            })
        })
    }
    fn verify(
        &self,
        locator: ProviderLocator,
        level: VerifyLevel,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<VerificationReport>> {
        Box::pin(async move {
            ctx.check_cancel()?;
            self.record("verify");
            let fault = self.take_fault(|f| {
                matches!(
                    f,
                    FakeFault::FailNextVerify(_) | FakeFault::NextVerifyWrongHash
                )
            });
            if let Some(FakeFault::FailNextVerify(e)) = fault {
                return Err(e);
            }
            let wrong_hash = matches!(fault, Some(FakeFault::NextVerifyWrongHash));
            let id = id_of(&locator)?;
            let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            Ok(match s.objects.get(&id) {
                Some(o) => VerificationReport {
                    exists: true,
                    size: Some(o.bytes.len() as u64),
                    payload_hash: (level == VerifyLevel::Hash).then(|| {
                        let mut h = fake_digest(&o.bytes);
                        if wrong_hash {
                            h.0[0] ^= 0xFF;
                        }
                        h
                    }),
                    level,
                },
                None => VerificationReport {
                    exists: false,
                    size: None,
                    payload_hash: None,
                    level,
                },
            })
        })
    }
    fn trash(
        &self,
        locator: ProviderLocator,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<TrashOutcome>> {
        Box::pin(async move {
            ctx.check_cancel()?;
            self.record("trash");
            if let Some(FakeFault::FailNextTrash(e)) =
                self.take_fault(|f| matches!(f, FakeFault::FailNextTrash(_)))
            {
                return Err(e);
            }
            let id = id_of(&locator)?;
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let o = s.objects.remove(&id).ok_or(ProviderError::NotFound)?;
            s.trash_seq += 1;
            let mut r = id.to_vec();
            r.extend_from_slice(&s.trash_seq.to_be_bytes());
            s.trash.insert(r.clone(), (id, o));
            Ok(TrashOutcome { trash: TrashRef(r) })
        })
    }
    fn restore(
        &self,
        req: RestoreRequest,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<RestoreOutcome>> {
        Box::pin(async move {
            ctx.check_cancel()?;
            self.record("restore");
            if let Some(FakeFault::FailNextRestore(e)) =
                self.take_fault(|f| matches!(f, FakeFault::FailNextRestore(_)))
            {
                return Err(e);
            }
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let (orig, _) = s
                .trash
                .get(&req.trash.0)
                .cloned()
                .ok_or(ProviderError::NotFound)?;
            let target = match &req.alternative {
                Some(l) => id_of(l)?,
                None => orig,
            };
            if s.objects.contains_key(&target) {
                return Err(ProviderError::Collision(
                    "restore target is occupied".into(),
                ));
            }
            let (_, o) = s
                .trash
                .remove(&req.trash.0)
                .ok_or(ProviderError::NotFound)?;
            s.objects.insert(target, o);
            Ok(RestoreOutcome {
                locator: locator_of(target),
            })
        })
    }
    fn list_trash(&self, ctx: OpContext) -> BoxFuture<'_, PResult<Vec<TrashItem>>> {
        Box::pin(async move {
            ctx.check_cancel()?;
            self.record("list_trash");
            let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            Ok(s.trash
                .iter()
                .map(|(r, (id, o))| TrashItem {
                    trash: TrashRef(r.clone()),
                    state: TrashItemState::Trashed,
                    original_locator: Some(locator_of(*id)),
                    size: Some(o.bytes.len() as u64),
                    payload_hash: Some(fake_digest(&o.bytes)),
                    trashed_at: None,
                })
                .collect())
        })
    }
    fn purge(
        &self,
        confirmation: PurgeConfirmation,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<PurgeOutcome>> {
        Box::pin(async move {
            ctx.check_cancel()?;
            self.record("purge");
            if let Some(FakeFault::FailNextPurge(e)) =
                self.take_fault(|f| matches!(f, FakeFault::FailNextPurge(_)))
            {
                return Err(e);
            }
            let _: Confirmation = confirmation.confirmed;
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            Ok(if s.trash.remove(&confirmation.trash.0).is_some() {
                PurgeOutcome::Purged
            } else {
                PurgeOutcome::AlreadyAbsent
            })
        })
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn parse_cursor(s: &str) -> Option<[u8; 16]> {
    if s.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}
