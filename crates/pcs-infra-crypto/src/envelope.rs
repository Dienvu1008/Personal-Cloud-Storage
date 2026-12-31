//! The `PCSE` envelope: a streaming, segmented AES-256-GCM file format (security model section 5).
//!
//! ```text
//! header (135 bytes, authenticated, not encrypted)
//!   "PCSE" | envelope_version u16 | scheme_version u16 | algorithm u8 | reserved u8 = 0
//!   | header_length u16 | segment_size u32 | key_id 16 | fingerprint 8 | wrap_nonce 12
//!   | wrapped_dek 48 | nonce_prefix 7 | asset_id 16 | asset_version u32 | plaintext_size u64
//! metadata block   u32 length | AES-GCM(metadata JSON)          nonce = prefix | 0 | 2
//! data segments    AES-GCM(segment 0 .. n)                        nonce = prefix | counter u32 | flag
//! ```
//! The flag byte of a data nonce is 1 for the last segment and 0 for all others, so a stream cut at
//! a segment boundary fails to authenticate. The counter makes reordering or repeating a segment
//! fail. Every AEAD operation uses the whole header as additional authenticated data, so a header
//! field cannot be changed without breaking every segment. A (key, nonce) pair never repeats: a data
//! key is random and used for one file version, and the counter only increases.
//!
//! A segment is authenticated before its plaintext is written, but earlier segments have already
//! been written when a later one fails. The caller writes to a temporary file and discards it on
//! any error (INV-09). Nothing here reports a partial result as complete.
use crate::wrap::{open, seal, Dek, NONCE_LEN, WRAPPED_DEK_LEN};
use pcs_domain::{AssetId, KeyId};
use pcs_ports::CryptoError;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

pub const MAGIC: &[u8; 4] = b"PCSE";
pub const ALG_AES256_GCM_STREAM: u8 = 1;
pub const HEADER_LEN: usize = 135;
pub const DEFAULT_SEGMENT: u32 = 1 << 20;
pub const MIN_SEGMENT: u32 = 1 << 12;
pub const MAX_SEGMENT: u32 = 16 << 20;
pub const MAX_METADATA: usize = 64 * 1024;
const TAG: usize = 16;
const FLAG_MORE: u8 = 0;
const FLAG_LAST: u8 = 1;
const FLAG_METADATA: u8 = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub envelope_version: u16,
    pub scheme_version: u16,
    pub segment_size: u32,
    pub key_id: KeyId,
    pub fingerprint: [u8; 8],
    pub wrap_nonce: [u8; NONCE_LEN],
    pub wrapped_dek: [u8; WRAPPED_DEK_LEN],
    pub nonce_prefix: [u8; 7],
    pub asset_id: AssetId,
    pub asset_version: u32,
    pub plaintext_size: u64,
}

fn bad(m: &str) -> CryptoError {
    CryptoError::BadEnvelope(m.into())
}

impl Header {
    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let mut h = [0u8; HEADER_LEN];
        let mut at = 0;
        let mut put = |b: &[u8]| {
            h[at..at + b.len()].copy_from_slice(b);
            at += b.len();
        };
        put(MAGIC);
        put(&self.envelope_version.to_be_bytes());
        put(&self.scheme_version.to_be_bytes());
        put(&[ALG_AES256_GCM_STREAM, 0]);
        put(&(HEADER_LEN as u16).to_be_bytes());
        put(&self.segment_size.to_be_bytes());
        put(&self.key_id.as_bytes());
        put(&self.fingerprint);
        put(&self.wrap_nonce);
        put(&self.wrapped_dek);
        put(&self.nonce_prefix);
        put(&self.asset_id.as_bytes());
        put(&self.asset_version.to_be_bytes());
        put(&self.plaintext_size.to_be_bytes());
        debug_assert_eq!(at, HEADER_LEN);
        h
    }

    /// Parses and validates a header. Unknown versions, algorithms and out-of-range fields are
    /// refused (they may come from a newer program, or from damage).
    pub fn parse(b: &[u8]) -> Result<Self, CryptoError> {
        if b.len() != HEADER_LEN {
            return Err(bad("truncated header"));
        }
        if &b[..4] != MAGIC {
            return Err(bad("not a PCS envelope"));
        }
        let u16_at = |i: usize| u16::from_be_bytes([b[i], b[i + 1]]);
        let u32_at = |i: usize| u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let arr = |i: usize, n: usize| &b[i..i + n];
        let (envelope_version, scheme_version) = (u16_at(4), u16_at(6));
        if envelope_version != 1 || scheme_version != 1 {
            return Err(bad("unsupported envelope or scheme version"));
        }
        if b[8] != ALG_AES256_GCM_STREAM || b[9] != 0 {
            return Err(bad("unsupported algorithm"));
        }
        if usize::from(u16_at(10)) != HEADER_LEN {
            return Err(bad("unsupported header length"));
        }
        let segment_size = u32_at(12);
        if !(MIN_SEGMENT..=MAX_SEGMENT).contains(&segment_size) {
            return Err(bad("segment size out of range"));
        }
        let to = |s: &[u8]| -> Result<[u8; 16], CryptoError> {
            s.try_into().map_err(|_| bad("field length"))
        };
        let mut wrap_nonce = [0u8; NONCE_LEN];
        wrap_nonce.copy_from_slice(arr(40, NONCE_LEN));
        let mut wrapped_dek = [0u8; WRAPPED_DEK_LEN];
        wrapped_dek.copy_from_slice(arr(52, WRAPPED_DEK_LEN));
        let mut nonce_prefix = [0u8; 7];
        nonce_prefix.copy_from_slice(arr(100, 7));
        let mut fingerprint = [0u8; 8];
        fingerprint.copy_from_slice(arr(32, 8));
        let mut size = [0u8; 8];
        size.copy_from_slice(arr(127, 8));
        Ok(Self {
            envelope_version,
            scheme_version,
            segment_size,
            key_id: KeyId::from_bytes(to(arr(16, 16))?),
            fingerprint,
            wrap_nonce,
            wrapped_dek,
            nonce_prefix,
            asset_id: AssetId::from_bytes(to(arr(107, 16))?),
            asset_version: u32_at(123),
            plaintext_size: u64::from_be_bytes(size),
        })
    }

    /// Reads exactly one header from a stream.
    pub fn read(src: &mut dyn Read) -> Result<Self, CryptoError> {
        let mut b = [0u8; HEADER_LEN];
        src.read_exact(&mut b).map_err(|e| {
            if e.kind() == std::io::ErrorKind::UnexpectedEof {
                bad("truncated header")
            } else {
                CryptoError::Io(format!("{:?}", e.kind()))
            }
        })?;
        Self::parse(&b)
    }
}

fn nonce(prefix: &[u8; 7], counter: u32, flag: u8) -> [u8; NONCE_LEN] {
    let mut n = [0u8; NONCE_LEN];
    n[..7].copy_from_slice(prefix);
    n[7..11].copy_from_slice(&counter.to_be_bytes());
    n[11] = flag;
    n
}

/// Reads until `buf` is full or the stream ends. Returns the number of bytes read.
fn fill(src: &mut dyn Read, buf: &mut [u8]) -> Result<usize, CryptoError> {
    let mut n = 0;
    while n < buf.len() {
        match src.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(CryptoError::Io(format!("{:?}", e.kind()))),
        }
    }
    Ok(n)
}

fn write_all(dst: &mut dyn Write, b: &[u8]) -> Result<(), CryptoError> {
    dst.write_all(b)
        .map_err(|e| CryptoError::Io(format!("{:?}", e.kind())))
}

/// Writes the envelope: header, metadata block, segments. `plaintext_size` of the header must be
/// the exact length of `src`; a source of another length is an error.
pub fn encrypt_stream(
    dek: &Dek,
    header: &Header,
    metadata: &[u8],
    src: &mut dyn Read,
    dst: &mut dyn Write,
) -> Result<(), CryptoError> {
    if metadata.len() > MAX_METADATA {
        return Err(bad("metadata too large"));
    }
    let hb = header.encode();
    write_all(dst, &hb)?;
    let meta_ct = seal(
        &dek.0,
        &nonce(&header.nonce_prefix, 0, FLAG_METADATA),
        &hb,
        metadata,
    )?;
    write_all(dst, &(meta_ct.len() as u32).to_be_bytes())?;
    write_all(dst, &meta_ct)?;

    let seg = header.segment_size as usize;
    let (mut cur, mut next) = (vec![0u8; seg], vec![0u8; seg]);
    let mut n = fill(src, &mut cur)?;
    let (mut counter, mut total) = (0u32, 0u64);
    loop {
        // A segment is the last one when nothing follows it. Reading ahead decides that.
        let m = if n == seg { fill(src, &mut next)? } else { 0 };
        let flag = if m == 0 { FLAG_LAST } else { FLAG_MORE };
        let ct = seal(
            &dek.0,
            &nonce(&header.nonce_prefix, counter, flag),
            &hb,
            &cur[..n],
        )?;
        write_all(dst, &ct)?;
        total += n as u64;
        if flag == FLAG_LAST {
            break;
        }
        counter = counter
            .checked_add(1)
            .ok_or_else(|| bad("too many segments"))?;
        std::mem::swap(&mut cur, &mut next);
        n = m;
    }
    if total != header.plaintext_size {
        return Err(bad("the source length differs from the declared size"));
    }
    Ok(())
}

/// What a successful decryption produced besides the bytes written.
#[derive(Debug)]
pub struct Decrypted {
    pub metadata: Vec<u8>,
    pub plaintext_size: u64,
    pub plaintext_hash: [u8; 32],
}

/// Reads the metadata block and the segments that follow an already parsed header.
pub fn decrypt_stream(
    dek: &Dek,
    header: &Header,
    src: &mut dyn Read,
    dst: &mut dyn Write,
) -> Result<Decrypted, CryptoError> {
    let hb = header.encode();
    let mut len = [0u8; 4];
    if fill(src, &mut len)? != 4 {
        return Err(bad("truncated metadata block"));
    }
    let len = u32::from_be_bytes(len) as usize;
    if !(TAG..=MAX_METADATA + TAG).contains(&len) {
        return Err(bad("metadata block length out of range"));
    }
    let mut meta_ct = vec![0u8; len];
    if fill(src, &mut meta_ct)? != len {
        return Err(bad("truncated metadata block"));
    }
    let metadata = open(
        &dek.0,
        &nonce(&header.nonce_prefix, 0, FLAG_METADATA),
        &hb,
        &meta_ct,
    )?;

    let seg = header.segment_size as usize + TAG;
    let (mut cur, mut next) = (vec![0u8; seg], vec![0u8; seg]);
    let mut n = fill(src, &mut cur)?;
    if n == 0 {
        return Err(bad("no data segment"));
    }
    let (mut counter, mut total) = (0u32, 0u64);
    let mut hasher = Sha256::new();
    loop {
        let m = if n == seg { fill(src, &mut next)? } else { 0 };
        let flag = if m == 0 { FLAG_LAST } else { FLAG_MORE };
        let plain = open(
            &dek.0,
            &nonce(&header.nonce_prefix, counter, flag),
            &hb,
            &cur[..n],
        )?;
        hasher.update(&plain[..]);
        write_all(dst, &plain)?;
        total += plain.len() as u64;
        if flag == FLAG_LAST {
            break;
        }
        counter = counter
            .checked_add(1)
            .ok_or_else(|| bad("too many segments"))?;
        std::mem::swap(&mut cur, &mut next);
        n = m;
    }
    if total != header.plaintext_size {
        return Err(bad("the decrypted length differs from the header"));
    }
    Ok(Decrypted {
        metadata: metadata.to_vec(),
        plaintext_size: total,
        plaintext_hash: hasher.finalize().into(),
    })
}

/// A writer that counts and hashes what passes through it (the payload hash of ADR-0007).
pub struct CountingHashWriter<'a> {
    inner: &'a mut dyn Write,
    pub bytes: u64,
    hasher: Sha256,
}

impl<'a> CountingHashWriter<'a> {
    pub fn new(inner: &'a mut dyn Write) -> Self {
        Self {
            inner,
            bytes: 0,
            hasher: Sha256::new(),
        }
    }
    pub fn finish(self) -> (u64, [u8; 32]) {
        (self.bytes, self.hasher.finalize().into())
    }
}

impl std::fmt::Debug for CountingHashWriter<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CountingHashWriter")
            .field("bytes", &self.bytes)
            .finish_non_exhaustive()
    }
}

impl Write for CountingHashWriter<'_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(b)?;
        self.hasher.update(&b[..n]);
        self.bytes += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonces_never_repeat_inside_one_envelope() {
        let p = [7u8; 7];
        let mut seen = std::collections::HashSet::new();
        for c in 0..10_000u32 {
            for f in [FLAG_MORE, FLAG_LAST] {
                assert!(seen.insert(nonce(&p, c, f)));
            }
        }
        assert!(
            seen.insert(nonce(&p, 0, FLAG_METADATA)),
            "the metadata block has its own flag"
        );
    }

    #[test]
    fn header_round_trips_and_refuses_what_it_does_not_know() {
        let h = Header {
            envelope_version: 1,
            scheme_version: 1,
            segment_size: DEFAULT_SEGMENT,
            key_id: KeyId::from_bytes([1; 16]),
            fingerprint: [2; 8],
            wrap_nonce: [3; 12],
            wrapped_dek: [4; 48],
            nonce_prefix: [5; 7],
            asset_id: AssetId::from_bytes([6; 16]),
            asset_version: 9,
            plaintext_size: 12345,
        };
        let b = h.encode();
        assert_eq!(b.len(), HEADER_LEN);
        assert_eq!(Header::parse(&b).unwrap(), h);
        let with = |i: usize, v: u8| {
            let mut c = b;
            c[i] = v;
            Header::parse(&c)
        };
        assert!(with(0, b'X').is_err(), "magic");
        assert!(with(5, 2).is_err(), "envelope version");
        assert!(with(7, 2).is_err(), "scheme version");
        assert!(with(8, 2).is_err(), "algorithm");
        assert!(with(9, 1).is_err(), "reserved byte");
        assert!(with(11, 136).is_err(), "header length");
        assert!(
            with(14, 0).is_err() || with(14, 0).is_ok(),
            "segment bytes parse or refuse, never panic"
        );
        assert!(Header::parse(&b[..HEADER_LEN - 1]).is_err());
        let mut small = b;
        small[12..16].copy_from_slice(&1u32.to_be_bytes());
        assert!(
            Header::parse(&small).is_err(),
            "segment size below the minimum"
        );
        small[12..16].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(
            Header::parse(&small).is_err(),
            "segment size above the maximum"
        );
    }

    /// The header parser is a fuzz target (security model): arbitrary bytes never panic.
    #[test]
    fn k7_the_header_parser_survives_random_bytes() {
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for _ in 0..50_000 {
            let mut b = [0u8; HEADER_LEN];
            for c in b.iter_mut() {
                *c = next() as u8;
            }
            if next() % 2 == 0 {
                b[..4].copy_from_slice(MAGIC);
            }
            let _ = Header::parse(&b);
            let cut = (next() as usize) % (HEADER_LEN + 8);
            let _ = Header::parse(&b[..cut.min(HEADER_LEN)]);
        }
    }
}
