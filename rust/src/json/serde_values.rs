//! The values of `serde_json` (feature `serde_json`).

use serde_json::{Map, Number};

use super::{write_list, ReadJson, Record, Shape, TextReader, Value, WriteFields, WriteJson};
use super::{Fields, Name};

impl WriteJson for Number {
    fn write_text(&self, out: &mut String) {
        out.push_str(&self.to_string());
    }
}

impl WriteJson for Map<String, serde_json::Value> {
    fn write_text(&self, out: &mut String) {
        let mut record = Record::new(out);
        self.write_fields(&mut record);
        record.end();
    }
}

impl WriteFields for Map<String, serde_json::Value> {
    fn write_fields(&self, record: &mut Record<'_>) {
        for (name, value) in self {
            record.field(name, value);
        }
    }
}

impl WriteJson for serde_json::Value {
    fn write_text(&self, out: &mut String) {
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(value) => value.write_text(out),
            Self::Number(value) => value.write_text(out),
            Self::String(value) => value.write_text(out),
            Self::Array(values) => write_list(values, out),
            Self::Object(fields) => fields.write_text(out),
        }
    }
}

fn number(value: f64) -> serde_json::Value {
    Number::from_f64(value).map_or(serde_json::Value::Null, serde_json::Value::Number)
}

impl From<Value> for serde_json::Value {
    fn from(value: Value) -> Self {
        match value {
            Value::Null => Self::Null,
            Value::Bool(value) => Self::Bool(value),
            Value::Unsigned(value) => Self::Number(value.into()),
            Value::Negative(value) => Self::Number(value.into()),
            Value::Float(value) => number(value),
            Value::String(value) => Self::String(value),
            Value::Array(values) => Self::Array(values.into_iter().map(Self::from).collect()),
            Value::Object(fields) => {
                let fields = fields.into_iter().map(|(name, value)| (name, value.into()));
                Self::Object(fields.collect())
            }
        }
    }
}

impl ReadJson for serde_json::Value {
    const SHAPE: &'static Shape = &Shape::MAP;

    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        match r.peek() {
            Some(b'[') => Vec::read(r).map(Self::Array),
            Some(b'{') => Map::read(r).map(Self::Object),
            _ => Value::read(r).map(Self::from),
        }
    }

    fn read_fields(fields: &mut Fields<'_, '_>) -> Result<Self, String> {
        if fields.in_list() {
            return fields.others().map(Self::Array);
        }
        Map::read_fields(fields).map(Self::Object)
    }
}

impl ReadJson for Map<String, serde_json::Value> {
    const SHAPE: &'static Shape = &Shape::MAP;

    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        let mut map = Self::new();
        r.record(|r, name| {
            map.insert(String::from_name(name.into())?, serde_json::Value::read(r)?);
            Ok(())
        })?;
        Ok(map)
    }

    fn read_fields(fields: &mut Fields<'_, '_>) -> Result<Self, String> {
        let mut map = Self::new();
        while let Some((name, value)) = fields.entry()? {
            map.insert(name, value);
        }
        Ok(map)
    }
}

impl ReadJson for Number {
    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        match r.peek() {
            Some(b'-' | b'0'..=b'9') => match Value::read(r)?.into() {
                serde_json::Value::Number(number) => Ok(number),
                _ => Err(r.wrong("number out of range")),
            },
            Some(b'[' | b'{') => Err(r.refuse_open("a JSON number")),
            _ => Err(r.unexpected("a JSON number")),
        }
    }
}
