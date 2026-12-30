//! Pooled bodies keep string references in the value and the UTF-8 text at the end.
use super::{canon_float, check_int, int_form, int_of, Codec};
use crate::ir::{admits_null, class, Class, Field, Literal, Node};
use crate::value::Value;
use crate::wire::*;
use std::collections::{HashMap, HashSet};

impl Codec {
    // Validation rules out aliases, so one lookup always reaches a concrete node.
    fn resolve<'a>(&'a self, node: &'a Node) -> &'a Node {
        match (node, &self.ir) {
            (Node::Ref(name), Node::Defs { defs, .. }) => &defs[self.definitions[name]].ty,
            _ => node,
        }
    }

    fn check_depth(&self, depth: u64) -> Result<()> {
        if depth > u64::from(self.limits.max_depth) {
            return err(ErrorCode::Depth, "value exceeds maximum depth");
        }
        Ok(())
    }

    fn check_length(&self, len: u64) -> Result<()> {
        if len > self.limits.max_byte_length {
            return err(ErrorCode::Limit, "string or bytes exceeds maximum length");
        }
        Ok(())
    }
}

pub(super) fn encode(codec: &Codec, value: &Value) -> Result<Vec<u8>> {
    let limits = &codec.limits;
    let mut enc = Encoder {
        codec,
        out: Vec::new(),
        budget: Budget::new(limits.max_total_items, limits.max_total_bytes),
        indices: HashMap::new(),
        strings: Vec::new(),
        block_len: 0,
    };
    enc.node(&codec.ir, value, 0).map_err(|e| e.within(""))?;
    enc.out.reserve(enc.block_len as usize);
    for text in enc.strings {
        enc.out.extend_from_slice(text.as_bytes());
    }
    enc.out.extend_from_slice(&enc.block_len.to_le_bytes());
    if enc.budget.total_bytes > limits.byte_budget(enc.out.len()) {
        return err(ErrorCode::Limit, "byte budget exceeded");
    }
    Ok(enc.out)
}

struct Encoder<'a, 'v> {
    codec: &'a Codec,
    out: Vec<u8>,
    budget: Budget,
    indices: HashMap<&'v str, u64>,
    strings: Vec<&'v str>,
    block_len: u32,
}

impl<'v> Encoder<'_, 'v> {
    fn string(&mut self, text: &'v str) -> Result<()> {
        let len = text.len() as u64;
        self.codec.check_length(len)?;
        self.budget.charge_bytes(len, "$")?;
        if let Some(&index) = self.indices.get(text) {
            return write_uleb(&mut self.out, index * 2 + 1);
        }
        self.block_len = u32::try_from(u64::from(self.block_len) + len)
            .map_err(|_| Error::new(ErrorCode::Limit, "string block exceeds u32"))?;
        self.indices.insert(text, self.strings.len() as u64);
        self.strings.push(text);
        write_uleb(&mut self.out, 2 * text.encode_utf16().count() as u64)
    }

    fn count(&mut self, len: usize, fixed: Option<u64>) -> Result<()> {
        let n = len as u64;
        if n > self.codec.limits.max_items {
            return err(ErrorCode::Limit, "too many entries");
        }
        if let Some(expected) = fixed {
            if n != expected {
                return err(ErrorCode::Type, "wrong fixed array length");
            }
        } else {
            write_uleb(&mut self.out, n)?;
        }
        self.budget.charge(n, "$")
    }

    fn array(
        &mut self,
        element: &Node,
        fixed: Option<u64>,
        items: &'v [Value],
        depth: u64,
    ) -> Result<()> {
        self.count(items.len(), fixed)?;
        for (i, item) in items.iter().enumerate() {
            self.node(element, item, depth + 1)
                .map_err(|e| e.within(&format!("[{i}]")))?;
        }
        Ok(())
    }

    fn map(&mut self, ty: &Node, entries: &'v [(String, Value)], depth: u64) -> Result<()> {
        self.count(entries.len(), None)?;
        let mut seen = HashSet::new();
        for (key, value) in entries {
            self.string(key)?;
            if !seen.insert(key) {
                return err(ErrorCode::Duplicate, "duplicate object key");
            }
            self.node(ty, value, depth + 1)
                .map_err(|e| e.within(&format!("[{key:?}]")))?;
        }
        Ok(())
    }

    fn fields(&mut self, fields: &[Field], value: &'v Value, depth: u64) -> Result<()> {
        let mut presence = Vec::new();
        let mut nulls = Vec::new();
        for f in fields {
            let item = value.get(&f.name);
            if item.is_none() && !f.optional {
                return err(ErrorCode::Required, format!("missing field {}", f.name));
            }
            let null = matches!(item, Some(Value::Null));
            if null && !f.nullable && !admits_null(self.codec.resolve(&f.ty)) {
                return err(ErrorCode::Type, format!("field {} cannot be null", f.name));
            }
            if f.optional {
                presence.push(item.is_some());
            }
            if f.nullable {
                nulls.push(null);
            }
        }
        write_bitmap(&mut self.out, &presence);
        write_bitmap(&mut self.out, &nulls);
        for f in fields {
            match value.get(&f.name) {
                None => {}
                Some(Value::Null) if f.nullable => {}
                Some(item) => self
                    .node(&f.ty, item, depth + 1)
                    .map_err(|e| e.within(&format!(".{}", f.name)))?,
            }
        }
        Ok(())
    }

    fn json(&mut self, value: &'v Value, depth: u64) -> Result<()> {
        match value {
            Value::Null => self.out.push(0),
            Value::Bool(b) => self.out.push(1 + *b as u8),
            Value::Int(_) | Value::Float(_) if int_of(value).is_some() => {
                let n = check_int(None, None, value, "$")?;
                self.out.push(3);
                write_uleb(&mut self.out, zigzag(n))?;
            }
            Value::Float(_) => {
                self.out.push(4);
                self.out
                    .extend_from_slice(&canon_float(value, "$")?.to_le_bytes());
            }
            Value::Str(s) => {
                self.out.push(5);
                self.string(s)?;
            }
            Value::Array(items) => {
                self.out.push(6);
                self.array(&Node::Json, None, items, depth)?;
            }
            Value::Object(entries) => {
                self.out.push(7);
                self.map(&Node::Json, entries, depth)?;
            }
            _ => return err(ErrorCode::Type, "expected JSON value"),
        }
        Ok(())
    }

    fn node(&mut self, node: &Node, value: &'v Value, depth: u64) -> Result<()> {
        self.codec.check_depth(depth)?;
        let mut node = node;
        loop {
            match (self.codec.resolve(node), value) {
                (Node::Defs { root, .. }, _) => node = root,
                (Node::OneOf(variants), _) => {
                    let kind = match value {
                        Value::Bool(_) => Class::Boolean,
                        Value::Int(_) | Value::Float(_) => Class::Number,
                        Value::Str(_) => Class::String,
                        Value::Bytes(_) => Class::Bytes,
                        Value::Array(_) => Class::Array,
                        Value::Object(_) => Class::Object,
                        Value::Null => return err(ErrorCode::Type, "null has no oneOf class"),
                    };
                    let Some(i) = variants
                        .iter()
                        .position(|v| class(self.codec.resolve(v)) == Some(kind))
                    else {
                        return err(ErrorCode::Type, "no matching oneOf class");
                    };
                    write_uleb(&mut self.out, i as u64)?;
                    node = &variants[i];
                }
                (Node::Union { tag, variants }, Value::Object(_)) => {
                    let name = value
                        .get(tag)
                        .ok_or_else(|| Error::new(ErrorCode::Required, "missing union tag"))?;
                    let Value::Str(name) = name else {
                        return err(ErrorCode::Type, "expected string union tag");
                    };
                    let Some(i) = variants.iter().position(|v| v.name == *name) else {
                        return err(ErrorCode::Type, "unknown union variant");
                    };
                    write_uleb(&mut self.out, i as u64)?;
                    node = &variants[i].ty;
                }
                (Node::Map(ty), Value::Object(entries)) => return self.map(ty, entries, depth),
                (Node::Json, _) => return self.json(value, depth),
                (Node::Struct(fields), Value::Object(_)) => {
                    return self.fields(fields, value, depth)
                }
                (Node::Array { element, length }, Value::Array(items)) => {
                    return self.array(element, *length, items, depth)
                }
                (Node::Nullable(inner), _) => {
                    let present = !matches!(value, Value::Null);
                    self.out.push(present as u8);
                    return if present {
                        self.node(inner, value, depth + 1)
                    } else {
                        Ok(())
                    };
                }
                (node, _) => return self.scalar(node, value),
            }
        }
    }

    fn scalar(&mut self, node: &Node, value: &'v Value) -> Result<()> {
        match (node, value) {
            (Node::Bool, Value::Bool(b)) => self.out.push(*b as u8),
            (Node::Int { min, max }, _) => {
                let n = check_int(*min, *max, value, "$")?;
                write_uleb(&mut self.out, int_form(*min, n)?)?;
            }
            (Node::Float64, _) => self
                .out
                .extend_from_slice(&canon_float(value, "$")?.to_le_bytes()),
            (Node::Str, Value::Str(s)) => self.string(s)?,
            (Node::Bytes, Value::Bytes(bytes)) => {
                let len = bytes.len() as u64;
                self.codec.check_length(len)?;
                self.budget.charge_bytes(len, "$")?;
                write_uleb(&mut self.out, len)?;
                self.out.extend_from_slice(bytes);
            }
            (Node::Enum(members), Value::Str(s)) => {
                let i = members
                    .iter()
                    .position(|m| m == s)
                    .ok_or_else(|| Error::new(ErrorCode::Type, "unknown enum member"))?;
                write_uleb(&mut self.out, i as u64)?;
            }
            (Node::Literal(Literal::Null), Value::Null) => {}
            (Node::Literal(Literal::Int(i)), _) if int_of(value) == Some(*i) => {}
            (Node::Literal(Literal::Str(s)), Value::Str(v)) if s == v => {}
            (Node::Literal(Literal::Bool(b)), Value::Bool(v)) if b == v => {}
            _ => return err(ErrorCode::Type, "value does not match schema"),
        }
        Ok(())
    }
}

pub(super) fn decode(codec: &Codec, body: &[u8]) -> Result<Value> {
    let Some((prefix, footer)) = body.split_last_chunk::<4>() else {
        return err(ErrorCode::Truncated, "missing string block length");
    };
    let Some(start) = prefix
        .len()
        .checked_sub(u32::from_le_bytes(*footer) as usize)
    else {
        return err(ErrorCode::Truncated, "string block exceeds body");
    };
    let (data, block) = prefix.split_at(start);
    let text = std::str::from_utf8(block)
        .map_err(|_| Error::new(ErrorCode::Utf8, "invalid UTF-8 string block"))?;
    let limits = &codec.limits;
    let budget = Budget::new(limits.max_total_items, limits.byte_budget(body.len()));
    let mut dec = Decoder {
        codec,
        reader: Reader::with_budget(data, budget),
        text,
        ascii: text.is_ascii(),
        strings: Vec::new(),
    };
    let value = dec.node(&codec.ir, 0).map_err(|e| e.within(""))?;
    dec.reader.expect_end()?;
    if !dec.text.is_empty() {
        return err(ErrorCode::Trailing, "unused string block text");
    }
    Ok(value)
}

struct Decoder<'a, 'b> {
    codec: &'a Codec,
    reader: Reader<'b>,
    text: &'b str,
    ascii: bool,
    strings: Vec<&'b str>,
}

fn index<'a, T>(reader: &mut Reader, list: &'a [T]) -> Result<&'a T> {
    let i = read_uleb(reader)?;
    if i >= list.len() as u64 {
        return err(ErrorCode::Range, "index out of range");
    }
    Ok(&list[i as usize])
}

/// Convert a UTF-16 length into a byte offset, scanning each scalar at most once.
fn byte_offset(text: &str, units: u64, ascii: bool) -> Result<usize> {
    if units > text.len() as u64 {
        return err(ErrorCode::Range, "string extends beyond block");
    }
    if ascii {
        return Ok(units as usize);
    }
    let mut left = units as usize;
    let mut chars = text.chars();
    while left != 0 {
        let c = chars
            .next()
            .ok_or_else(|| Error::new(ErrorCode::Range, "string extends beyond block"))?;
        left = left
            .checked_sub(c.len_utf16())
            .ok_or_else(|| Error::new(ErrorCode::Range, "string splits a scalar"))?;
    }
    Ok(text.len() - chars.as_str().len())
}

impl<'b> Decoder<'_, 'b> {
    fn string(&mut self) -> Result<&'b str> {
        let r = read_uleb(&mut self.reader)?;
        let n = r >> 1;
        if r & 1 != 0 {
            if n >= self.strings.len() as u64 {
                return err(ErrorCode::Range, "unknown string reference");
            }
            let text = self.strings[n as usize];
            self.reader.charge_bytes(text.len() as u64, "$")?;
            return Ok(text);
        }
        let offset = byte_offset(self.text, n, self.ascii)?;
        self.codec.check_length(offset as u64)?;
        self.reader.charge_bytes(offset as u64, "$")?;
        let (text, rest) = self.text.split_at(offset);
        self.text = rest;
        self.strings.push(text);
        Ok(text)
    }

    fn count(&mut self, fixed: Option<u64>) -> Result<usize> {
        let n = match fixed {
            Some(n) => n,
            None => read_uleb(&mut self.reader)?,
        };
        // The floor also proves the count fits usize on a 32-bit host.
        if n > self.codec.limits.max_items || n > self.reader.remaining() as u64 {
            return err(
                ErrorCode::Limit,
                "count exceeds item or remaining input limit",
            );
        }
        self.reader.charge_items(n as usize, "$")?;
        Ok(n as usize)
    }

    fn array(&mut self, element: &Node, fixed: Option<u64>, depth: u64) -> Result<Value> {
        let count = self.count(fixed)?;
        let mut items = Vec::with_capacity(count.min(4096));
        for i in 0..count {
            let item = self.node(element, depth + 1);
            items.push(item.map_err(|e| e.within(&format!("[{i}]")))?);
        }
        Ok(Value::Array(items))
    }

    fn map(&mut self, ty: &Node, depth: u64) -> Result<Value> {
        let count = self.count(None)?;
        let mut entries = Vec::new();
        let mut seen = HashSet::new();
        for _ in 0..count {
            let key = self.string()?;
            if !seen.insert(key) {
                return err(ErrorCode::Duplicate, "duplicate object key");
            }
            let value = self
                .node(ty, depth + 1)
                .map_err(|e| e.within(&format!("[{key:?}]")))?;
            entries.push((key.to_owned(), value));
        }
        Ok(Value::Object(entries))
    }

    fn fields(&mut self, fields: &[Field], tag: Option<(&str, &str)>, depth: u64) -> Result<Value> {
        let optional = fields.iter().filter(|f| f.optional).count();
        let nullable = fields.iter().filter(|f| f.nullable).count();
        let mut presence = read_bitmap(&mut self.reader, optional, "$")?.into_iter();
        let mut nulls = read_bitmap(&mut self.reader, nullable, "$")?.into_iter();
        let mut entries = Vec::with_capacity(fields.len() + usize::from(tag.is_some()));
        if let Some((tag, name)) = tag {
            entries.push((tag.to_owned(), Value::Str(name.to_owned())));
        }
        for f in fields {
            let present = !f.optional || presence.next() == Some(true);
            let null = f.nullable && nulls.next() == Some(true);
            if !present {
                if null {
                    return err(ErrorCode::Bitmap, "absent field marked null");
                }
                continue;
            }
            let value = if null {
                Value::Null
            } else {
                self.node(&f.ty, depth + 1)
                    .map_err(|e| e.within(&format!(".{}", f.name)))?
            };
            entries.push((f.name.clone(), value));
        }
        Ok(Value::Object(entries))
    }

    fn float(&mut self) -> Result<f64> {
        let mut bytes = [0; 8];
        bytes.copy_from_slice(self.reader.take(8)?);
        super::dec_float_bits(u64::from_le_bytes(bytes), "$")
    }

    fn integer(&mut self, min: Option<i64>, max: Option<i64>) -> Result<Value> {
        let raw = read_uleb(&mut self.reader)?;
        let value = match min {
            Some(lo) => i128::from(raw) + i128::from(lo),
            None => i128::from(unzigzag(raw)),
        };
        super::decoded_int(min, max, value, "$").map(Value::Int)
    }

    fn json(&mut self, depth: u64) -> Result<Value> {
        match self.reader.u8()? {
            0 => Ok(Value::Null),
            1 => Ok(Value::Bool(false)),
            2 => Ok(Value::Bool(true)),
            3 => self.integer(None, None),
            4 => {
                let f = self.float()?;
                if int_of(&Value::Float(f)).is_some() {
                    return err(ErrorCode::Float, "safe integer encoded as JSON float");
                }
                Ok(Value::Float(f))
            }
            5 => Ok(Value::Str(self.string()?.to_owned())),
            6 => self.array(&Node::Json, None, depth),
            7 => self.map(&Node::Json, depth),
            _ => err(ErrorCode::Marker, "invalid JSON marker"),
        }
    }

    fn node(&mut self, node: &Node, depth: u64) -> Result<Value> {
        self.codec.check_depth(depth)?;
        let mut node = node;
        let mut tag = None;
        loop {
            match self.codec.resolve(node) {
                Node::Defs { root, .. } => node = root,
                Node::OneOf(variants) => node = index(&mut self.reader, variants)?,
                Node::Union { tag: key, variants } => {
                    let variant = index(&mut self.reader, variants)?;
                    tag = Some((key.as_str(), variant.name.as_str()));
                    node = &variant.ty;
                }
                Node::Map(ty) => return self.map(ty, depth),
                Node::Json => return self.json(depth),
                Node::Array { element, length } => return self.array(element, *length, depth),
                Node::Struct(fields) => return self.fields(fields, tag, depth),
                Node::Nullable(inner) => {
                    return match self.reader.u8()? {
                        0 => Ok(Value::Null),
                        1 => self.node(inner, depth + 1),
                        _ => err(ErrorCode::Marker, "invalid nullable marker"),
                    }
                }
                Node::Bool => {
                    return match self.reader.u8()? {
                        0 => Ok(Value::Bool(false)),
                        1 => Ok(Value::Bool(true)),
                        _ => err(ErrorCode::Marker, "invalid boolean marker"),
                    }
                }
                Node::Int { min, max } => return self.integer(*min, *max),
                Node::Float64 => return self.float().map(Value::Float),
                Node::Str => return Ok(Value::Str(self.string()?.to_owned())),
                Node::Bytes => {
                    let n = read_uleb(&mut self.reader)?;
                    self.codec.check_length(n)?;
                    self.reader.charge_bytes(n, "$")?;
                    if n > self.reader.remaining() as u64 {
                        return err(ErrorCode::Truncated, "bytes extend beyond value");
                    }
                    return Ok(Value::Bytes(self.reader.take(n as usize)?.to_vec()));
                }
                Node::Enum(members) => {
                    return Ok(Value::Str(index(&mut self.reader, members)?.clone()))
                }
                Node::Literal(lit) => {
                    return Ok(match lit {
                        Literal::Null => Value::Null,
                        Literal::Bool(b) => Value::Bool(*b),
                        Literal::Int(n) => Value::Int(*n),
                        Literal::Str(s) => Value::Str(s.clone()),
                    })
                }
                Node::Ref(_) => unreachable!("validated definitions cannot be aliases"),
            }
        }
    }
}
