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
    enc.node(&codec.ir, value, 0)?;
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
        for item in items {
            self.node(element, item, depth + 1)?;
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
            self.node(ty, value, depth + 1)?;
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
                Some(item) => self.node(&f.ty, item, depth + 1)?,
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
