//! Snapshots: a component's state between requests, signed so the browser can't change it.

use std::fmt;
use std::fmt::Write as _;

use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Map, Value};
use sha2::Sha256;
use subtle::ConstantTimeEq;

/// A component's state between requests, as Livewire's PHP snapshot: its properties, its memo,
/// and a checksum over both that the browser can't forge.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Snapshot {
    pub data: Map<String, Value>,
    pub memo: Map<String, Value>,
    pub checksum: String,
}

impl Snapshot {
    /// The snapshot as the JSON the browser stores.
    pub fn encode(&self) -> String {
        let mut root = Map::new();
        root.insert("data".into(), Value::Object(self.data.clone()));
        root.insert("memo".into(), Value::Object(self.memo.clone()));
        root.insert("checksum".into(), Value::String(self.checksum.clone()));
        Value::Object(root).to_string()
    }

    /// The component's ID, from the memo.
    pub fn id(&self) -> &str {
        self.memo.get("id").and_then(Value::as_str).unwrap_or_default()
    }

    /// The component's name, from the memo.
    pub fn name(&self) -> &str {
        self.memo.get("name").and_then(Value::as_str).unwrap_or_default()
    }
}

/// Signs and verifies snapshots with the application's key, as `Checksum` does in PHP.
#[derive(Clone)]
pub(crate) struct Signer {
    key: Vec<u8>,
}

impl fmt::Debug for Signer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Signer").finish_non_exhaustive()
    }
}

impl Signer {
    pub fn new(key: Vec<u8>) -> Self {
        Self { key }
    }

    /// The HMAC-SHA256 of `parts`, in hex.
    pub fn mac(&self, parts: &[&[u8]]) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.key).expect("HMAC takes a key of any length");
        for part in parts {
            mac.update(part);
        }
        hex(&mac.finalize().into_bytes())
    }

    /// Whether `signature` is the HMAC of `parts`, compared in constant time.
    pub fn verify(&self, parts: &[&[u8]], signature: &str) -> bool {
        let expected = self.mac(parts);
        expected.as_bytes().ct_eq(signature.as_bytes()).into()
    }

    /// The checksum of a snapshot's data and memo. The memo's children are left out, because the
    /// browser rewrites them as it morphs the page.
    pub fn checksum(&self, data: &Map<String, Value>, memo: &Map<String, Value>) -> String {
        let signed_memo: Map<String, Value> = memo
            .iter()
            .filter(|(key, _)| key.as_str() != "children")
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        let mut root = Map::new();
        root.insert("data".into(), Value::Object(data.clone()));
        root.insert("memo".into(), Value::Object(signed_memo));
        self.mac(&[canonical(&Value::Object(root)).as_bytes()])
    }

    /// A snapshot of `data` and `memo`, signed.
    pub fn sign(&self, data: Map<String, Value>, memo: Map<String, Value>) -> Snapshot {
        let checksum = self.checksum(&data, &memo);
        Snapshot { data, memo, checksum }
    }

    /// Decodes a snapshot the browser sent and verifies its checksum.
    pub fn parse(&self, encoded: &str) -> Result<Snapshot, CorruptPayload> {
        let Ok(Value::Object(mut root)) = serde_json::from_str::<Value>(encoded) else {
            return Err(CorruptPayload);
        };
        let (Some(Value::Object(data)), Some(Value::Object(memo)), Some(Value::String(checksum))) =
            (root.remove("data"), root.remove("memo"), root.remove("checksum"))
        else {
            return Err(CorruptPayload);
        };
        if !memo.get("id").is_some_and(Value::is_string) || !memo.get("name").is_some_and(Value::is_string) {
            return Err(CorruptPayload);
        }
        let expected = self.checksum(&data, &memo);
        if !bool::from(expected.as_bytes().ct_eq(checksum.as_bytes())) {
            return Err(CorruptPayload);
        }
        Ok(Snapshot { data, memo, checksum })
    }
}

/// JSON in one spelling, whichever spelling it arrived in: object keys sorted, and numbers as
/// JavaScript writes them, so a snapshot the browser parsed and wrote again has the checksum it
/// was signed with.
pub(crate) fn canonical(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                let _ = write!(out, "{integer}");
            } else if let Some(integer) = number.as_u64() {
                let _ = write!(out, "{integer}");
            } else {
                let float = number.as_f64().unwrap_or_default();
                #[allow(clippy::cast_possible_truncation, clippy::float_cmp)]
                if float.fract() == 0.0 && float.abs() < 1e15 {
                    let _ = write!(out, "{}", float as i64);
                } else {
                    let _ = write!(out, "{float}");
                }
            }
        }
        Value::String(text) => out.push_str(&Value::String(text.clone()).to_string()),
        Value::Array(list) => {
            out.push('[');
            for (index, item) in list.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (index, key) in keys.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                write_canonical(&map[key], out);
            }
            out.push('}');
        }
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// A snapshot whose checksum doesn't match, as `CorruptComponentPayloadException`: the browser,
/// or someone else, changed it. The browser gets a `419`, and livewire.js offers to reload the
/// page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, laravel::errors::Status)]
#[status(419)]
pub struct CorruptPayload;

impl fmt::Display for CorruptPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("livewire: the component's snapshot was tampered with or is corrupt")
    }
}

impl std::error::Error for CorruptPayload {}

/// An update request that breaks a payload limit, such as `LIVEWIRE_PAYLOAD_MAX_CALLS`. The
/// browser gets a `422`; a body over `LIVEWIRE_PAYLOAD_MAX_SIZE` gets a `413` instead.
#[derive(Debug, Clone, PartialEq, Eq, laravel::errors::Status)]
#[status(422)]
pub struct PayloadLimit {
    /// The limit, such as `number of calls`.
    pub limit: &'static str,
    /// What the request had.
    pub actual: usize,
    /// What the limit allows.
    pub max: usize,
}

impl fmt::Display for PayloadLimit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "livewire: the request's {} ({}) exceeds the limit of {}",
            self.limit, self.actual, self.max
        )
    }
}

impl std::error::Error for PayloadLimit {}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn signer() -> Signer {
        Signer::new(b"secret".to_vec())
    }

    #[test]
    fn the_checksum_survives_reordering_and_number_spelling() {
        let signer = signer();
        let data = json!({ "b": 1.0, "a": [1, 2.5] }).as_object().cloned().unwrap();
        let memo = json!({ "id": "x", "name": "counter", "children": {} })
            .as_object()
            .cloned()
            .unwrap();
        let snapshot = signer.sign(data, memo);

        let rewritten = format!(
            r#"{{"memo":{{"name":"counter","id":"x","children":{{"a":["div","y"]}}}},"checksum":"{}","data":{{"a":[1,2.5],"b":1}}}}"#,
            snapshot.checksum
        );
        assert!(signer.parse(&rewritten).is_ok());
        assert!(signer.parse(&snapshot.encode()).is_ok());
    }

    #[test]
    fn a_changed_snapshot_is_corrupt() {
        let signer = signer();
        let snapshot = signer.sign(
            json!({ "count": 1 }).as_object().cloned().unwrap(),
            json!({ "id": "x", "name": "counter" }).as_object().cloned().unwrap(),
        );
        let tampered = snapshot.encode().replace("\"count\":1", "\"count\":2");
        assert_eq!(signer.parse(&tampered), Err(CorruptPayload));
        assert_eq!(signer.parse("not json"), Err(CorruptPayload));
        assert_eq!(
            Signer::new(b"other".to_vec()).parse(&snapshot.encode()),
            Err(CorruptPayload)
        );
    }
}
