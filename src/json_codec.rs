use super::*;
use serde_core::de::{
    Deserialize, DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor,
};
use serde_json::value::RawValue;
use std::{cell::Cell, io};

/// Maximum encoded size of one codec value.
pub const MAX_JSON_BYTES: usize = 8 * MAX_SOURCE_BYTES;
/// Maximum number of nested JSON objects and arrays in codec input.
pub const MAX_JSON_DEPTH: usize = 16;
/// Maximum number of integers in a codec buffer.
pub const MAX_JSON_BUFFER_ITEMS: usize = 1_000_000;

struct Reader<'a> {
    remaining: usize,
    depth_exceeded: &'a Cell<bool>,
    unrepresentable_number: &'a Cell<bool>,
    domain: &'static str,
}

impl Reader<'_> {
    fn descend<E: Error>(&self) -> std::result::Result<Self, E> {
        let Some(remaining) = self.remaining.checked_sub(1) else {
            self.depth_exceeded.set(true);
            return Err(E::custom("JSON nesting limit exceeded"));
        };
        Ok(Self { remaining, ..*self })
    }
}

impl<'de> DeserializeSeed<'de> for Reader<'_> {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<Value, D::Error> {
        // RawValue checks the token's JSON grammar without converting numbers.
        // Decode containers with this same visitor to retain depth and duplicate checks.
        let token = <&RawValue>::deserialize(deserializer)?;
        let raw = token.get();
        let value = match raw.as_bytes().first() {
            Some(b'-' | b'0'..=b'9') => {
                if let Ok(integer) = raw.parse::<i64>() {
                    return Ok(Value::from(integer));
                }
                match serde_json::from_str::<Value>(raw) {
                    Ok(number) => return Ok(number),
                    Err(_) => {
                        self.unrepresentable_number.set(true);
                        return Ok(Value::Null);
                    }
                }
            }
            Some(b'{') => serde_json::Deserializer::from_str(raw).deserialize_map(self),
            Some(b'[') => serde_json::Deserializer::from_str(raw).deserialize_seq(self),
            _ => serde_json::from_str(raw),
        };
        value.map_err(D::Error::custom)
    }
}

impl<'de> Visitor<'de> for Reader<'_> {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON without duplicate object members")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Value, A::Error> {
        let mut object = serde_json::Map::new();
        let child = self.descend()?;
        while let Some(key) = map.next_key::<String>()? {
            if object.contains_key(&key) {
                return Err(A::Error::custom(format!(
                    "duplicate {} member {key}",
                    self.domain
                )));
            }
            let value = map.next_value_seed(Reader { ..child })?;
            object.insert(key, value);
        }
        Ok(Value::Object(object))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Value, A::Error> {
        let mut items = Vec::new();
        let child = self.descend()?;
        while let Some(value) = seq.next_element_seed(Reader { ..child })? {
            items.push(value);
        }
        Ok(Value::Array(items))
    }
}

fn limit(detail: &str) -> Value {
    error("E_LIMIT", 0, detail)
}

pub(super) fn read(raw: &str, domain: &'static str) -> Result<Value> {
    let depth_exceeded = Cell::new(false);
    let unrepresentable_number = Cell::new(false);
    let mut deserializer = serde_json::Deserializer::from_str(raw);
    Reader {
        remaining: MAX_JSON_DEPTH,
        depth_exceeded: &depth_exceeded,
        unrepresentable_number: &unrepresentable_number,
        domain,
    }
    .deserialize(&mut deserializer)
    .and_then(|value| deserializer.end().map(|()| value))
    .map_err(|e| {
        if depth_exceeded.get() {
            limit("JSON nesting limit exceeded")
        } else {
            error("E_JSON", 0, e)
        }
    })
    .and_then(|value| {
        if unrepresentable_number.get() {
            Err(error(
                "E_TYPE",
                0,
                "JSON number is outside the representable range",
            ))
        } else {
            Ok(value)
        }
    })
}

impl Program {
    /// Decode one bounded JSON value according to a declared or built-in A0 type.
    pub fn decode_json(&self, type_name: &str, raw: &str) -> Result<Value> {
        if raw.len() > MAX_JSON_BYTES {
            return Err(limit("JSON byte limit exceeded"));
        }
        let ty = parse::ty(type_name, type_name, 0, &self.records, &self.enums)?;
        let value = read(raw, "JSON")?;
        self.validate_json(&ty, &value, true)?;
        Ok(value)
    }

    /// Encode a validated value as compact, bounded JSON.
    pub fn encode_json(&self, type_name: &str, value: &Value) -> Result<String> {
        let ty = parse::ty(type_name, type_name, 0, &self.records, &self.enums)?;
        self.validate_json(&ty, value, true)?;
        let mut output = BoundedOutput::default();
        serde_json::to_writer(&mut output, value).map_err(|e| match output.code {
            Some("E_LIMIT") => limit("JSON byte limit exceeded"),
            Some("E_ALLOC") => error("E_ALLOC", 0, "could not allocate JSON output"),
            _ => error("E_JSON", 0, e),
        })?;
        Ok(String::from_utf8(output.bytes).expect("JSON writer emits UTF-8"))
    }

    pub(super) fn validate_json(&self, ty: &Ty, value: &Value, bounded: bool) -> Result<()> {
        let mismatch = || error("E_TYPE", 0, format!("expected JSON for {}", ty.name()));
        let valid = match ty {
            Ty::Bool => value.is_boolean(),
            Ty::Int => value.as_i64().is_some(),
            Ty::Optional => value.is_null() || value.as_i64().is_some(),
            Ty::Outcome => value == "E_BOUNDS" || value.as_i64().is_some(),
            Ty::Enum(name) => value
                .as_i64()
                .is_some_and(|code| self.enums[name].values().any(|&known| known == code)),
            Ty::Text => {
                if value.as_str().ok_or_else(mismatch)?.len() > MAX_SOURCE_BYTES {
                    return Err(limit("text byte limit exceeded"));
                }
                true
            }
            Ty::Buf | Ty::BorrowedBuf => {
                let items = value.as_array().ok_or_else(mismatch)?;
                if bounded && items.len() > MAX_JSON_BUFFER_ITEMS {
                    return Err(limit("integer buffer item limit exceeded"));
                }
                items.iter().all(|item| item.as_i64().is_some())
            }
            Ty::TextBuf | Ty::BorrowedTextBuf => {
                let items = value.as_array().ok_or_else(mismatch)?;
                if items.len() > MAX_TEXT_BUFFER_ITEMS {
                    return Err(limit("text buffer item limit exceeded"));
                }
                let mut remaining = MAX_TEXT_BUFFER_BYTES;
                for item in items {
                    remaining = remaining
                        .checked_sub(item.as_str().ok_or_else(mismatch)?.len())
                        .ok_or_else(|| limit("text buffer byte limit exceeded"))?;
                }
                true
            }
            Ty::Record(name) => {
                let fields = &self.records[name];
                let input = value.as_object().ok_or_else(mismatch)?;
                if fields.len() != input.len() {
                    return Err(mismatch());
                }
                for (field, kind) in fields {
                    self.validate_json(kind, input.get(field).ok_or_else(mismatch)?, bounded)?;
                }
                true
            }
        };
        if valid { Ok(()) } else { Err(mismatch()) }
    }
}

#[derive(Default)]
struct BoundedOutput {
    bytes: Vec<u8>,
    code: Option<&'static str>,
}

impl io::Write for BoundedOutput {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > MAX_JSON_BYTES - self.bytes.len() {
            self.code = Some("E_LIMIT");
            return Err(io::Error::other("JSON byte limit exceeded"));
        }
        self.bytes.try_reserve(data.len()).map_err(|_| {
            self.code = Some("E_ALLOC");
            io::Error::other("could not allocate JSON output")
        })?;
        self.bytes.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
