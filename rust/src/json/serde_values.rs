//! The values of `serde_json` (feature `serde_json`).

use serde_json::{Map, Number, Value};

use super::derive::{Fields, Shape, WriteFields};
use super::reader::{Kind, TextReader};
use super::refusal::Refused;
use super::writer::{write_list, Record};
use super::{ReadJson, WriteJson};

impl WriteJson for Number {
    fn write_json(&self, out: &mut String) {
        out.push_str(&self.to_string());
    }
}

impl WriteJson for Map<String, Value> {
    fn write_json(&self, out: &mut String) {
        let mut record = Record::new(out);
        self.write_fields(&mut record);
        record.end();
    }
}

impl WriteFields for Map<String, Value> {
    fn write_fields(&self, record: &mut Record<'_>) {
        for (name, value) in self {
            record.field(name, value);
        }
    }
}

impl WriteJson for Value {
    fn write_json(&self, out: &mut String) {
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(value) => value.write_json(out),
            Self::Number(value) => value.write_json(out),
            Self::String(value) => value.write_json(out),
            Self::Array(values) => write_list(values, out),
            Self::Object(fields) => fields.write_json(out),
        }
    }
}

impl ReadJson for Value {
    fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
        Ok(match r.kind()? {
            Kind::Null => {
                r.letters("null")?;
                Self::Null
            }
            Kind::Bool => Self::Bool(bool::read_json(r)?),
            Kind::Number => Self::Number(Number::read_json(r)?),
            Kind::Text => Self::String(String::read_json(r)?),
            Kind::List => Self::Array(Vec::read_json(r)?),
            Kind::Object => Self::Object(Map::read_json(r)?),
        })
    }

    const SHAPE: &'static Shape = &Shape::MAP;

    fn read_fields(fields: &mut Fields<'_, '_>) -> Result<Self, Refused> {
        if fields.in_list() {
            return fields.others().map(Self::Array);
        }
        Map::read_fields(fields).map(Self::Object)
    }
}

impl ReadJson for Map<String, Value> {
    fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
        let mut map = Self::new();
        r.object(|r, name| {
            map.insert(name.to_owned(), Value::read_json(r)?);
            Ok(())
        })?;
        Ok(map)
    }

    const SHAPE: &'static Shape = &Shape::MAP;

    fn read_fields(fields: &mut Fields<'_, '_>) -> Result<Self, Refused> {
        let mut map = Self::new();
        while let Some((name, value)) = fields.entry()? {
            map.insert(name, value);
        }
        Ok(map)
    }
}

impl ReadJson for Number {
    fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
        let number = r.number()?;
        if let Ok(whole) = number.parse::<u64>() {
            return Ok(whole.into());
        }
        // it reads "-0" as a number with a fraction
        if let Some(whole) = number.parse::<i64>().ok().filter(|whole| *whole < 0) {
            return Ok(whole.into());
        }
        let value = r.float(number)?;
        Self::from_f64(value).ok_or_else(|| r.too_large(number))
    }
}
