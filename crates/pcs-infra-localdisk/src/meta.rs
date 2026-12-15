//! Versioned line-format metadata (`*.meta.pcs`, `meta.pcs`). Replaces JSON because `serde_json` is not
//! approved for this crate (U-1).
//!
//! ```text
//! pcs-meta 1
//! kind=<kind>
//! key=value      (one per line, keys from an allowed set, no duplicates)
//! ```
//! Values are percent-escaped: `%`, `=`, CR, LF and every byte below 0x20 or equal to 0x7F.
//! Non-ASCII UTF-8 is kept as is, so any path round-trips exactly.
use std::collections::BTreeMap;

pub const HEADER: &str = "pcs-meta 1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meta {
    pub kind: String,
    pub fields: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetaError(pub String);

impl std::fmt::Display for MetaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invalid metadata: {}", self.0)
    }
}

pub fn escape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for c in v.chars() {
        let u = c as u32;
        if c == '%' || c == '=' || u < 0x20 || u == 0x7F {
            out.push_str(&format!("%{u:02X}"));
        } else {
            out.push(c);
        }
    }
    out
}

pub fn unescape(v: &str) -> Result<String, MetaError> {
    let mut bytes = Vec::with_capacity(v.len());
    let raw = v.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' {
            let h = v
                .get(i + 1..i + 3)
                .ok_or_else(|| MetaError("truncated escape".into()))?;
            let b = u8::from_str_radix(h, 16).map_err(|_| MetaError("bad escape".into()))?;
            bytes.push(b);
            i += 3;
        } else {
            bytes.push(raw[i]);
            i += 1;
        }
    }
    String::from_utf8(bytes).map_err(|_| MetaError("not UTF-8 after unescaping".into()))
}

impl Meta {
    pub fn new(kind: &str) -> Self {
        Self {
            kind: kind.into(),
            fields: BTreeMap::new(),
        }
    }
    pub fn set(&mut self, key: &str, value: impl Into<String>) -> &mut Self {
        self.fields.insert(key.into(), value.into());
        self
    }
    pub fn get(&self, key: &str) -> Option<&str> {
        self.fields.get(key).map(String::as_str)
    }
    pub fn require(&self, key: &str) -> Result<&str, MetaError> {
        self.get(key)
            .ok_or_else(|| MetaError(format!("missing {key}")))
    }

    /// Fixed order (sorted keys), so the same metadata always serializes to the same bytes.
    pub fn serialize(&self) -> String {
        let mut s = format!("{HEADER}\nkind={}\n", escape(&self.kind));
        for (k, v) in &self.fields {
            s.push_str(k);
            s.push('=');
            s.push_str(&escape(v));
            s.push('\n');
        }
        s
    }

    /// Strict parse: exact header, known kind, only allowed keys, no duplicates, valid escapes.
    pub fn parse(text: &str, kind: &str, allowed: &[&str]) -> Result<Self, MetaError> {
        let mut lines = text.split('\n');
        if lines.next() != Some(HEADER) {
            return Err(MetaError("missing or unsupported header".into()));
        }
        let kind_line = lines
            .next()
            .ok_or_else(|| MetaError("missing kind".into()))?;
        let got_kind = kind_line
            .strip_prefix("kind=")
            .ok_or_else(|| MetaError("missing kind".into()))?;
        if unescape(got_kind)? != kind {
            return Err(MetaError(format!("expected kind {kind}")));
        }
        let mut m = Meta::new(kind);
        for line in lines {
            if line.is_empty() {
                continue;
            }
            let (k, v) = line
                .split_once('=')
                .ok_or_else(|| MetaError("line without '='".into()))?;
            if !allowed.contains(&k) {
                return Err(MetaError(format!("unknown key {k}")));
            }
            if m.fields.insert(k.to_string(), unescape(v)?).is_some() {
                return Err(MetaError(format!("duplicate key {k}")));
            }
        }
        Ok(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_of_arbitrary_values() {
        let samples = [
            "plain",
            "with=equals",
            "per%cent",
            "new\nline",
            "cr\rlf",
            "tab\tx",
            "Caf\u{e9}/\u{1f600}",
            "",
            "%41",
            "a=b=c\n",
        ];
        let mut m = Meta::new("sidecar");
        for (i, s) in samples.iter().enumerate() {
            m.set(&format!("k{i}"), *s);
        }
        let keys: Vec<String> = (0..samples.len()).map(|i| format!("k{i}")).collect();
        let allowed: Vec<&str> = keys.iter().map(String::as_str).collect();
        let back = Meta::parse(&m.serialize(), "sidecar", &allowed).unwrap();
        assert_eq!(back, m);
        assert_eq!(m.serialize(), back.serialize(), "deterministic bytes");
    }

    #[test]
    fn generated_values_round_trip() {
        let mut seed: u64 = 99;
        for _ in 0..2000 {
            let mut s = String::new();
            for _ in 0..(seed % 12) {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let c = char::from_u32((seed % 0x2FF) as u32).unwrap_or('x');
                s.push(c);
            }
            let mut m = Meta::new("t");
            m.set("v", s.clone());
            let back = Meta::parse(&m.serialize(), "t", &["v"]).unwrap();
            assert_eq!(back.get("v"), Some(s.as_str()));
        }
    }

    #[test]
    fn malformed_input_is_rejected() {
        let ok = "pcs-meta 1\nkind=x\na=1\n";
        assert!(Meta::parse(ok, "x", &["a"]).is_ok());
        for bad in [
            "pcs-meta 2\nkind=x\n",
            "kind=x\n",
            "pcs-meta 1\nkind=y\n",
            "pcs-meta 1\nkind=x\nb=1\n",
            "pcs-meta 1\nkind=x\na=1\na=2\n",
            "pcs-meta 1\nkind=x\na=%G1\n",
            "pcs-meta 1\nkind=x\na=%4\n",
            "pcs-meta 1\nkind=x\nnoequals\n",
            "",
        ] {
            assert!(Meta::parse(bad, "x", &["a"]).is_err(), "{bad:?}");
        }
    }
}
