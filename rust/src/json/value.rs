//! [`Value`] in JSON text.

use super::reader::{Kind, TextReader};
use super::refusal::Refused;
use super::writer::{write_entries, write_list, write_str};
use super::{ReadJson, WriteJson};
use crate::{ErrorCode, Value};

/// Bytes are padded base64, as in the JSON that negotiation falls back to, and a float that is not
/// finite is null.
impl WriteJson for Value {
    fn write_json(&self, out: &mut String) {
        match self {
            Value::Null => out.push_str("null"),
            Value::Bool(value) => value.write_json(out),
            Value::Int(value) => value.write_json(out),
            Value::Float(value) => value.write_json(out),
            Value::Str(value) => value.write_json(out),
            Value::Bytes(value) => write_base64(value, out),
            Value::Array(values) => write_list(values, out),
            Value::Object(entries) => {
                let write = |(name, value): &(String, Value), out: &mut String| {
                    write_str(name, out);
                    out.push(':');
                    value.write_json(out);
                };
                write_entries(['{', '}'], entries, write, out);
            }
        }
    }
}

/// Entries keep their order, and a name that an object has twice is refused. So is an integer that
/// an `i64` cannot hold.
impl ReadJson for Value {
    fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
        Ok(match r.kind()? {
            Kind::Null => {
                r.letters("null")?;
                Value::Null
            }
            Kind::Bool => Value::Bool(bool::read_json(r)?),
            Kind::Number => {
                let number = r.number()?;
                match number.parse() {
                    Ok(value) if number != "-0" => Value::Int(value),
                    _ if number != "-0" && !number.contains(['.', 'e', 'E']) => {
                        let at = r.at - number.len();
                        return Err(r.unfit(ErrorCode::Range, "an integer of 64 bits", at));
                    }
                    _ => Value::Float(r.float(number)?),
                }
            }
            Kind::Text => Value::Str(String::read_json(r)?),
            Kind::List => Value::Array(Vec::read_json(r)?),
            Kind::Object => {
                let begin = r.at;
                let mut entries = Vec::new();
                r.object(|r, name| {
                    entries.push((name.to_owned(), Value::read_json(r)?));
                    Ok(())
                })?;
                if let Some(name) = twice(&entries) {
                    let why = ["the name `", name, "` is there twice"].concat();
                    return Err(r.fail(ErrorCode::Duplicate, why, begin));
                }
                Value::Object(entries)
            }
        })
    }
}

fn twice(entries: &[(String, Value)]) -> Option<&str> {
    let mut names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
    names.sort_unstable();
    let pair = names.windows(2).find(|pair| pair[0] == pair[1])?;
    Some(pair[0])
}

fn write_base64(bytes: &[u8], out: &mut String) {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    out.push('"');
    for part in bytes.chunks(3) {
        let mut three = [0; 4];
        three[1..=part.len()].copy_from_slice(part);
        let bits = u32::from_be_bytes(three) as usize;
        for at in 0..4 {
            out.push(match at <= part.len() {
                true => char::from(LETTERS[bits >> (18 - 6 * at) & 63]),
                false => '=',
            });
        }
    }
    out.push('"');
}
