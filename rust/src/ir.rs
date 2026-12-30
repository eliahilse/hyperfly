use crate::wire::{err, ErrorCode, Result, INT_MAX, INT_MIN};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

/// A schema constant that occupies no body bytes.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum Literal {
    /// The null value.
    Null,
    /// A fixed boolean.
    Bool(bool),
    /// A fixed integer in the [`INT_MIN`] to [`INT_MAX`] domain.
    Int(i64),
    /// A fixed UTF-8 string.
    Str(String),
}

/// A schema node; struct fields and enum members retain their declared order.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    /// A boolean.
    Bool,
    /// A JSON-safe integer with optional inclusive bounds.
    Int {
        /// Inclusive lower bound; `None` permits values down to [`INT_MIN`].
        min: Option<i64>,
        /// Inclusive upper bound; `None` permits values up to [`INT_MAX`].
        max: Option<i64>,
    },
    /// A finite IEEE 754 binary64 number; encoding normalizes negative zero.
    Float64,
    /// A UTF-8 string, length-prefixed or pooled according to the plan.
    Str,
    /// Length-prefixed raw bytes.
    Bytes,
    /// A constant value with no body payload.
    Literal(Literal),
    /// Unique, nonempty string members indexed in declared order.
    Enum(Vec<String>),
    /// Null or an inner value; nested nullable nodes and nullable null literals are invalid.
    Nullable(Box<Node>),
    /// An ordered sequence of values of one type.
    Array {
        /// The schema of each element.
        element: Box<Node>,
        /// Exact element count, or `None` for a count carried in the body.
        length: Option<u64>,
    },
    /// An object whose fields are encoded in declared order.
    Struct(Vec<Field>),
    /// One of several structs told apart by a string field; [`Plan::Pooled`] only.
    Union {
        /// The name of the field that tells the variants apart.
        tag: String,
        /// The variants, indexed in declared order; each type is a struct or a reference to one.
        variants: Vec<Named>,
    },
    /// One of several types told apart by the host type of the value; [`Plan::Pooled`] only.
    OneOf(Vec<Node>),
    /// String keys with values of one type; [`Plan::Pooled`] only.
    Map(Box<Node>),
    /// Any JSON value; [`Plan::Pooled`] only.
    Json,
    /// Named definitions and the node that uses them, at the root of a schema; [`Plan::Pooled`] only.
    Defs {
        /// The definitions, in declared order.
        defs: Vec<Named>,
        /// The schema of the value.
        root: Box<Node>,
    },
    /// The definition of this name; [`Plan::Pooled`] only.
    Ref(String),
}

/// A named schema: a variant of a [`Node::Union`] or a definition of a [`Node::Defs`].
#[derive(Debug, Clone, PartialEq)]
pub struct Named {
    /// Unique, nonempty name.
    pub name: String,
    /// The schema it names.
    pub ty: Node,
}

/// A named struct field with independent absence and null permissions.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// Unique, nonempty name; `__proto__` and decimal array indices below `2^32 - 1` are invalid.
    pub name: String,
    /// The schema used for a present, non-null value.
    pub ty: Node,
    /// Whether the field may be absent; false makes it required.
    pub optional: bool,
    /// Whether a present field may be null via the struct's null bitmap.
    /// Cannot wrap a type that admits null, including JSON or a reference to such a type.
    pub nullable: bool,
}

fn portable_field_name(name: &str) -> bool {
    if name == "__proto__" {
        return false;
    }
    let is_index = !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_digit())
        && (name == "0" || name.as_bytes()[0] != b'0')
        && name
            .parse::<u64>()
            .map(|n| n < 0xffff_ffff)
            .unwrap_or(false);
    !is_index
}

enum Pending<'a> {
    Node(&'a Node, String),
    Fields(&'a [Field], std::collections::HashSet<&'a str>, String),
}

pub fn validate(node: &Node, path: &str) -> Result<()> {
    let mut stack = vec![Pending::Node(node, path.to_owned())];
    while let Some(pending) = stack.pop() {
        match pending {
            Pending::Node(node, path) => validate_node(node, path, &mut stack)?,
            Pending::Fields(fields, seen, path) => validate_field(fields, seen, path, &mut stack)?,
        }
    }
    Ok(())
}

fn validate_node<'a>(node: &'a Node, path: String, stack: &mut Vec<Pending<'a>>) -> Result<()> {
    match node {
        Node::Bool | Node::Float64 | Node::Str | Node::Bytes => Ok(()),
        Node::Int { min, max } => {
            if let Some(lo) = min {
                if *lo < INT_MIN || *lo > INT_MAX {
                    return err(
                        ErrorCode::Ir,
                        format!("{path}: int min outside the v0 domain"),
                    );
                }
            }
            if let Some(hi) = max {
                if *hi < INT_MIN || *hi > INT_MAX {
                    return err(
                        ErrorCode::Ir,
                        format!("{path}: int max outside the v0 domain"),
                    );
                }
            }
            if let (Some(lo), Some(hi)) = (min, max) {
                if lo > hi {
                    return err(ErrorCode::Ir, format!("{path}: int min exceeds max"));
                }
            }
            Ok(())
        }
        Node::Literal(Literal::Int(v)) => {
            if *v < INT_MIN || *v > INT_MAX {
                return err(
                    ErrorCode::Ir,
                    format!("{path}: literal outside the v0 domain"),
                );
            }
            Ok(())
        }
        Node::Literal(_) => Ok(()),
        Node::Enum(members) => {
            if members.is_empty() {
                return err(
                    ErrorCode::Ir,
                    format!("{path}: enum needs at least one member"),
                );
            }
            let mut seen = std::collections::HashSet::new();
            for m in members {
                if m.is_empty() || !seen.insert(m) {
                    return err(ErrorCode::Ir, format!("{path}: invalid enum members"));
                }
            }
            Ok(())
        }
        Node::Nullable(inner) => {
            if matches!(**inner, Node::Nullable(_)) {
                return err(
                    ErrorCode::Ir,
                    format!("{path}: nullable(nullable) is invalid"),
                );
            }
            if matches!(**inner, Node::Literal(Literal::Null)) {
                return err(
                    ErrorCode::Ir,
                    format!("{path}: nullable(literal null) has two encodings for null"),
                );
            }
            stack.push(Pending::Node(inner, format!("{path}?")));
            Ok(())
        }
        Node::Array { element, length } => {
            if let Some(n) = length {
                if *n > INT_MAX as u64 {
                    return err(
                        ErrorCode::Ir,
                        format!("{path}: fixed array length outside the v0 domain"),
                    );
                }
            }
            stack.push(Pending::Node(element, format!("{path}[]")));
            Ok(())
        }
        Node::Struct(fields) => {
            stack.push(Pending::Fields(
                fields,
                std::collections::HashSet::new(),
                path,
            ));
            Ok(())
        }
        Node::Union { .. }
        | Node::OneOf(_)
        | Node::Map(_)
        | Node::Json
        | Node::Defs { .. }
        | Node::Ref(_) => err(
            ErrorCode::Ir,
            format!("{path}: this kind needs the pooled plan"),
        ),
    }
}

fn validate_field<'a>(
    fields: &'a [Field],
    mut seen: std::collections::HashSet<&'a str>,
    path: String,
    stack: &mut Vec<Pending<'a>>,
) -> Result<()> {
    let Some((f, rest)) = fields.split_first() else {
        return Ok(());
    };
    if f.name.is_empty() || !seen.insert(&f.name) {
        return err(ErrorCode::Ir, format!("{path}: invalid field names"));
    }
    if !portable_field_name(&f.name) {
        return err(
            ErrorCode::Ir,
            format!("{path}.{}: field name is not portable", f.name),
        );
    }
    if f.nullable && matches!(f.ty, Node::Nullable(_)) {
        return err(
            ErrorCode::Ir,
            format!("{path}.{}: nullable flag on a nullable type", f.name),
        );
    }
    if f.nullable && matches!(f.ty, Node::Literal(Literal::Null)) {
        return err(
            ErrorCode::Ir,
            format!(
                "{path}.{}: nullable flag on a null literal has two encodings for null",
                f.name
            ),
        );
    }
    let child = format!("{path}.{}", f.name);
    stack.push(Pending::Fields(rest, seen, path));
    stack.push(Pending::Node(&f.ty, child));
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Class {
    Boolean,
    Number,
    String,
    Bytes,
    Array,
    Object,
}

pub(crate) fn class(node: &Node) -> Option<Class> {
    Some(match node {
        Node::Bool | Node::Literal(Literal::Bool(_)) => Class::Boolean,
        Node::Int { .. } | Node::Float64 | Node::Literal(Literal::Int(_)) => Class::Number,
        Node::Str | Node::Enum(_) | Node::Literal(Literal::Str(_)) => Class::String,
        Node::Bytes => Class::Bytes,
        Node::Array { .. } => Class::Array,
        Node::Struct(_) | Node::Union { .. } | Node::Map(_) => Class::Object,
        _ => return None,
    })
}

pub(crate) fn admits_null(node: &Node) -> bool {
    matches!(
        node,
        Node::Json | Node::Nullable(_) | Node::Literal(Literal::Null)
    )
}

/// A fact becomes true once enough children prove it. Each edge fires at
/// most once, even across cycles and long chains of named definitions.
#[derive(Default)]
struct Rule {
    needed: usize,
    parents: Vec<usize>,
}

fn propagate(rules: &mut [Rule]) {
    let mut ready: Vec<_> = (0..rules.len()).filter(|&i| rules[i].needed == 0).collect();
    while let Some(i) = ready.pop() {
        for parent in std::mem::take(&mut rules[i].parents) {
            let needed = &mut rules[parent].needed;
            if *needed > 0 {
                *needed -= 1;
                if *needed == 0 {
                    ready.push(parent);
                }
            }
        }
    }
}

#[derive(Default)]
struct Graph<'a> {
    pending: Vec<(usize, &'a Node)>,
    finite: Vec<Rule>,
    payload: Vec<Rule>,
}

impl<'a> Graph<'a> {
    fn add(&mut self, node: &'a Node) -> usize {
        let i = self.finite.len();
        self.finite.push(Rule::default());
        self.payload.push(Rule::default());
        self.pending.push((i, node));
        i
    }
}

pub(crate) fn validate_pooled<'a>(ir: &'a Node) -> Result<HashMap<String, usize>> {
    let (defs, root): (&[Named], &Node) = match ir {
        Node::Defs { defs, root } if !defs.is_empty() => (defs, root),
        Node::Defs { .. } => return err(ErrorCode::Ir, "empty definitions"),
        _ => (&[], ir),
    };
    let mut names = HashMap::new();
    let mut graph = Graph::default();
    for (i, def) in defs.iter().enumerate() {
        if def.name.is_empty()
            || names.insert(def.name.clone(), i).is_some()
            || matches!(def.ty, Node::Ref(_))
        {
            return err(ErrorCode::Ir, "invalid definition name or alias");
        }
    }
    // Reserve the first slots for definitions, visiting each on its first reference.
    graph.finite.resize_with(defs.len(), Rule::default);
    graph.payload.resize_with(defs.len(), Rule::default);
    graph.add(root);
    let mut reached = vec![false; defs.len()];
    let mut elements = Vec::new();
    while let Some((i, node)) = graph.pending.pop() {
        let resolve = |node: &'a Node| -> Result<&'a Node> {
            if let Node::Ref(name) = node {
                let Some(&j) = names.get(name) else {
                    return err(ErrorCode::Ir, "unknown definition");
                };
                Ok(&defs[j].ty)
            } else {
                Ok(node)
            }
        };
        match node {
            Node::Defs { .. } => return err(ErrorCode::Ir, "defs must be the root"),
            Node::Ref(name) => {
                let target = resolve(node)?;
                let j = names[name];
                if !reached[j] {
                    graph.pending.push((j, target));
                    reached[j] = true;
                }
                graph.finite[i].needed = 1;
                graph.finite[j].parents.push(i);
                graph.payload[i].needed = 1;
                graph.payload[j].parents.push(i);
            }
            Node::Nullable(inner) => {
                if admits_null(resolve(inner)?) {
                    return err(ErrorCode::Ir, "nullable has two encodings for null");
                }
                graph.add(inner);
            }
            Node::Map(value) => {
                graph.add(value);
            }
            Node::Array { element, length } => {
                if length.is_some_and(|n| n > INT_MAX as u64) {
                    return err(ErrorCode::Ir, "array length outside the v0 domain");
                }
                let j = graph.add(element);
                elements.push(j);
                // A positive array has payload because every element type must have it.
                match length {
                    Some(0) => graph.payload[i].needed = 1,
                    Some(_) => {
                        graph.finite[i].needed = 1;
                        graph.finite[j].parents.push(i);
                    }
                    None => {}
                }
            }
            Node::Struct(fields) => {
                let mut seen = HashSet::new();
                graph.payload[i].needed = 1;
                for f in fields {
                    if f.name.is_empty() || !portable_field_name(&f.name) || !seen.insert(&f.name) {
                        return err(ErrorCode::Ir, "invalid field name");
                    }
                    if f.nullable && admits_null(resolve(&f.ty)?) {
                        return err(ErrorCode::Ir, "field has two encodings for null");
                    }
                    let j = graph.add(&f.ty);
                    if f.optional || f.nullable {
                        graph.payload[i].needed = 0;
                    } else {
                        graph.finite[i].needed += 1;
                        graph.finite[j].parents.push(i);
                        graph.payload[j].parents.push(i);
                    }
                }
            }
            Node::Union { tag, variants } => {
                if tag.is_empty() || !portable_field_name(tag) || variants.is_empty() {
                    return err(ErrorCode::Ir, "invalid union tag or empty variants");
                }
                let mut seen = HashSet::new();
                graph.finite[i].needed = 1;
                for v in variants {
                    let Node::Struct(fields) = resolve(&v.ty)? else {
                        return err(ErrorCode::Ir, "union variant must be a struct");
                    };
                    if v.name.is_empty()
                        || !seen.insert(&v.name)
                        || fields.iter().any(|f| f.name == *tag)
                    {
                        return err(ErrorCode::Ir, "invalid union variant name or tag collision");
                    }
                    let j = graph.add(&v.ty);
                    graph.finite[j].parents.push(i);
                }
            }
            Node::OneOf(variants) => {
                let mut seen = HashSet::new();
                graph.finite[i].needed = 1;
                for v in variants {
                    let Some(kind) = class(resolve(v)?) else {
                        return err(ErrorCode::Ir, "oneOf variant has no class");
                    };
                    if !seen.insert(kind) {
                        return err(ErrorCode::Ir, "repeated oneOf class");
                    }
                    let j = graph.add(v);
                    graph.finite[j].parents.push(i);
                }
                if seen.len() < 2 || (seen.contains(&Class::String) && seen.contains(&Class::Bytes))
                {
                    return err(ErrorCode::Ir, "invalid oneOf classes");
                }
            }
            Node::Json => {}
            leaf => {
                validate(leaf, "$")?;
                if matches!(leaf, Node::Literal(_)) {
                    graph.payload[i].needed = 1;
                }
            }
        }
    }
    if reached.contains(&false) {
        return err(ErrorCode::Ir, "unreachable definition");
    }
    propagate(&mut graph.finite);
    if graph.finite[..defs.len()]
        .iter()
        .any(|rule| rule.needed > 0)
    {
        return err(ErrorCode::Ir, "definition has no finite value");
    }
    propagate(&mut graph.payload);
    if elements.iter().any(|&i| graph.payload[i].needed > 0) {
        return err(ErrorCode::Ir, "array element has no payload");
    }
    Ok(names)
}

const MAX_ARTIFACT_NESTING: usize = 512;

fn profile_nesting(profile: &Profile) -> usize {
    profile
        .columns
        .iter()
        .map(|c| {
            let grammar = c.grammar.as_deref();
            if grammar.is_some_and(|g| g.iter().any(|t| matches!(t, GrammarToken::Num(_)))) {
                7
            } else if c.derived.is_some() || grammar.is_some_and(|g| !g.is_empty()) {
                6
            } else if c.dict.is_some() || grammar.is_some() {
                5
            } else {
                4
            }
        })
        .max()
        .unwrap_or(3)
}

/// Rejects an artifact that would nest JSON containers deeper than 512, without recursion.
pub fn check_artifact_nesting(ir: &Node, profile: Option<&Profile>) -> Result<()> {
    let mut deepest = profile.map_or(2, profile_nesting);
    let mut stack = vec![(ir, 2usize)];
    while let Some((node, depth)) = stack.pop() {
        if deepest > MAX_ARTIFACT_NESTING {
            break;
        }
        deepest = deepest.max(depth);
        match node {
            Node::Enum(_) => deepest = deepest.max(depth + 1),
            Node::Nullable(inner) | Node::Map(inner) => stack.push((inner, depth + 1)),
            Node::OneOf(variants) => {
                deepest = deepest.max(depth + 1);
                stack.extend(variants.iter().map(|v| (v, depth + 2)));
            }
            Node::Union { variants, .. } | Node::Defs { defs: variants, .. } => {
                deepest = deepest.max(depth + 1);
                stack.extend(variants.iter().map(|v| (&v.ty, depth + 3)));
                if let Node::Defs { root, .. } = node {
                    stack.push((root, depth + 1));
                }
            }
            Node::Array { element, .. } => stack.push((element, depth + 1)),
            Node::Struct(fields) => {
                deepest = deepest.max(if fields.is_empty() {
                    depth + 1
                } else {
                    depth + 2
                });
                stack.extend(fields.iter().map(|f| (&f.ty, depth + 3)));
            }
            _ => {}
        }
    }
    if deepest > MAX_ARTIFACT_NESTING {
        return err(
            ErrorCode::Ir,
            format!("$: artifact nests deeper than {MAX_ARTIFACT_NESTING}"),
        );
    }
    Ok(())
}

/// Drops `node` without recursion, for schemas too deep for the recursive drop.
pub fn dismantle(node: Node) {
    let mut stack = vec![node];
    while let Some(node) = stack.pop() {
        match node {
            Node::Nullable(inner) => stack.push(*inner),
            Node::Array { element, .. } => stack.push(*element),
            Node::Struct(fields) => stack.extend(fields.into_iter().map(|f| f.ty)),
            Node::Union { variants, .. } => stack.extend(variants.into_iter().map(|v| v.ty)),
            Node::OneOf(variants) => stack.extend(variants),
            Node::Map(value) => stack.push(*value),
            Node::Defs { defs, root } => {
                stack.extend(defs.into_iter().map(|d| d.ty));
                stack.push(*root);
            }
            _ => {}
        }
    }
}

fn esc(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u00{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

enum Part<'a> {
    Node(&'a Node),
    Text(&'static str),
    Name(&'a str),
    Length(u64),
}

fn named_parts<'a>(list: &'a [Named], stack: &mut Vec<Part<'a>>) {
    for (i, entry) in list.iter().enumerate().rev() {
        stack.push(Part::Text("}"));
        stack.push(Part::Node(&entry.ty));
        stack.push(Part::Name(&entry.name));
        if i > 0 {
            stack.push(Part::Text(","));
        }
    }
}

/// Appends canonical schema JSON to `out` in declared order, without validation.
pub fn serialize_node(node: &Node, out: &mut String) {
    use Part::{Name, Text};
    let mut stack = vec![Part::Node(node)];
    while let Some(part) = stack.pop() {
        let node = match part {
            Part::Node(node) => node,
            Text(text) => {
                out.push_str(text);
                continue;
            }
            Name(name) => {
                out.push_str(r#"{"name":"#);
                esc(name, out);
                out.push_str(r#","type":"#);
                continue;
            }
            Part::Length(n) => {
                out.push_str(&format!(r#","length":{n}"#));
                continue;
            }
        };
        match node {
            Node::Bool => out.push_str(r#"{"kind":"bool"}"#),
            Node::Float64 => out.push_str(r#"{"kind":"float64"}"#),
            Node::Str => out.push_str(r#"{"kind":"string"}"#),
            Node::Bytes => out.push_str(r#"{"kind":"bytes"}"#),
            Node::Int { min, max } => {
                out.push_str(r#"{"kind":"int""#);
                if let Some(lo) = min {
                    out.push_str(&format!(r#","min":{lo}"#));
                }
                if let Some(hi) = max {
                    out.push_str(&format!(r#","max":{hi}"#));
                }
                out.push('}');
            }
            Node::Literal(v) => {
                out.push_str(r#"{"kind":"literal","value":"#);
                match v {
                    Literal::Null => out.push_str("null"),
                    Literal::Bool(true) => out.push_str("true"),
                    Literal::Bool(false) => out.push_str("false"),
                    Literal::Int(n) => out.push_str(&n.to_string()),
                    Literal::Str(s) => esc(s, out),
                }
                out.push('}');
            }
            Node::Enum(members) => {
                out.push_str(r#"{"kind":"enum","members":["#);
                for (i, m) in members.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    esc(m, out);
                }
                out.push_str("]}");
            }
            Node::Nullable(inner) => {
                out.push_str(r#"{"kind":"nullable","inner":"#);
                stack.extend([Text("}"), Part::Node(inner)]);
            }
            Node::Array { element, length } => {
                out.push_str(r#"{"kind":"array","element":"#);
                stack.push(Text("}"));
                if let Some(n) = length {
                    stack.push(Part::Length(*n));
                }
                stack.push(Part::Node(element));
            }
            Node::Struct(fields) => {
                out.push_str(r#"{"kind":"struct","fields":["#);
                stack.push(Text("]}"));
                for (i, f) in fields.iter().enumerate().rev() {
                    stack.push(Text("}"));
                    if f.nullable {
                        stack.push(Text(r#","nullable":true"#));
                    }
                    if f.optional {
                        stack.push(Text(r#","optional":true"#));
                    }
                    stack.push(Part::Node(&f.ty));
                    stack.push(Name(&f.name));
                    if i > 0 {
                        stack.push(Text(","));
                    }
                }
            }
            Node::Union { tag, variants } => {
                out.push_str(r#"{"kind":"union","tag":"#);
                esc(tag, out);
                out.push_str(r#","variants":["#);
                stack.push(Text("]}"));
                named_parts(variants, &mut stack);
            }
            Node::OneOf(variants) => {
                out.push_str(r#"{"kind":"oneOf","variants":["#);
                stack.push(Text("]}"));
                for (i, v) in variants.iter().enumerate().rev() {
                    stack.push(Part::Node(v));
                    if i > 0 {
                        stack.push(Text(","));
                    }
                }
            }
            Node::Map(value) => {
                out.push_str(r#"{"kind":"map","value":"#);
                stack.extend([Text("}"), Part::Node(value)]);
            }
            Node::Json => out.push_str(r#"{"kind":"json"}"#),
            Node::Defs { defs, root } => {
                out.push_str(r#"{"kind":"defs","defs":["#);
                stack.extend([Text("}"), Part::Node(root), Text(r#"],"root":"#)]);
                named_parts(defs, &mut stack);
            }
            Node::Ref(name) => {
                out.push_str(r#"{"kind":"ref","name":"#);
                esc(name, out);
                out.push('}');
            }
        }
    }
}

/// The body layout included in the canonical artifact and fingerprint.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Plan {
    /// Row layout version 1.
    Row,
    /// Columnar layout version 5 for eligible arrays of structs, with row fallback elsewhere.
    Columnar,
    /// Pooled layout version 1: every distinct string once, and the node kinds that need it.
    Pooled,
}

impl Plan {
    fn layout(self) -> &'static str {
        match self {
            Plan::Row => "row",
            Plan::Columnar => "columnar",
            Plan::Pooled => "pooled",
        }
    }

    fn version(self) -> u32 {
        match self {
            Plan::Row => 1,
            Plan::Columnar => 5,
            Plan::Pooled => 1,
        }
    }
}

/// Maximum entries per profile string dictionary: 16383 (14-bit nonzero codes).
pub const MAX_DICT_ENTRIES: usize = 16383;

/// Exact ASCII letter case used to match and render grammar digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GrammarCase {
    /// Lowercase letters; required for base 10.
    Lower,
    /// Uppercase letters for base 16 or 36.
    Upper,
}

impl GrammarCase {
    /// Returns the canonical profile spelling, `"lower"` or `"upper"`.
    pub fn as_str(self) -> &'static str {
        match self {
            GrammarCase::Lower => "lower",
            GrammarCase::Upper => "upper",
        }
    }
}

/// An unsigned grammar number rendered with an exact, zero-padded digit width.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrammarNum {
    /// Radix: 10, 16, or 36.
    pub base: u32,
    /// Digit count, at least 1; maximum 15 for base 10, 13 for base 16, or 10 for base 36.
    pub len: u32,
    /// Exact digit case; base 10 requires [`GrammarCase::Lower`].
    pub case: GrammarCase,
}

/// One token in a string grammar, matched in sequence without case folding.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrammarToken {
    /// A nonempty verbatim string; adjacent literal tokens are invalid.
    Lit(String),
    /// A fixed-width numeric lane.
    Num(GrammarNum),
}

/// A string mapping indexed by another column's dictionary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Derivation {
    /// Earlier string column ordinal in the same eligible array; must have a profile dictionary.
    pub source: usize,
    /// Derived strings at the source dictionary's indices; lengths must match, duplicates are allowed.
    pub values: Vec<String>,
}

/// Decode-critical knowledge for one string column; at least one coding option is required.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileColumn {
    /// Zero-based leaf ordinal from a depth-first schema walk in declared order.
    /// Each eligible array contributes its flattened leaves without further descent.
    pub leaf: usize,
    /// Optional dictionary of 1 to [`MAX_DICT_ENTRIES`] unique strings, in code order.
    pub dict: Option<Vec<String>>,
    /// Optional sequence of 1 to 8 tokens, including at least one numeric token.
    pub grammar: Option<Vec<GrammarToken>>,
    /// Optional mapping from an earlier column's dictionary to this column's values.
    pub derived: Option<Derivation>,
}

impl ProfileColumn {
    /// Returns an entry for string leaf ordinal `leaf` with no coding options set.
    pub fn new(leaf: usize) -> ProfileColumn {
        ProfileColumn {
            leaf,
            dict: None,
            grammar: None,
            derived: None,
        }
    }

    /// Sets the dictionary.
    pub fn with_dict(mut self, dict: Vec<String>) -> Self {
        self.dict = Some(dict);
        self
    }

    /// Sets the grammar.
    pub fn with_grammar(mut self, grammar: Vec<GrammarToken>) -> Self {
        self.grammar = Some(grammar);
        self
    }

    /// Sets the derivation.
    pub fn with_derived(mut self, derived: Derivation) -> Self {
        self.derived = Some(derived);
        self
    }
}

/// A columnar profile whose column content is embedded in the canonical artifact.
///
/// ```
/// use hyperfly_core::{Codec, CompileOptions, Field, Node, Plan, Profile, ProfileColumn, Value};
///
/// let ir = Node::Array {
///     element: Box::new(Node::Struct(vec![Field {
///         name: "status".into(),
///         ty: Node::Str,
///         optional: false,
///         nullable: false,
///     }])),
///     length: None,
/// };
/// let profile = Profile::new(
///     1,
///     vec![ProfileColumn::new(0).with_dict(vec!["active".into(), "paused".into()])],
/// );
/// let options = CompileOptions::new().with_plan(Plan::Columnar);
/// let plain = Codec::compile(ir.clone(), options.clone())?;
/// let codec = Codec::compile(ir, options.with_profile(profile))?;
///
/// let value = Value::Array(vec![
///     Value::Object(vec![("status".into(), Value::Str("active".into()))]),
///     Value::Object(vec![("status".into(), Value::Str("paused".into()))]),
/// ]);
/// assert_eq!(codec.decode(&codec.encode(&value)?)?, value);
/// assert_ne!(codec.fingerprint(), plain.fingerprint());
/// # Ok::<(), hyperfly_core::Error>(())
/// ```
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    /// Profile version: 1 permits dictionaries only; 2 also permits grammars and derivations.
    pub version: u32,
    /// Nonempty column entries sorted by unique, ascending string leaf ordinal.
    pub columns: Vec<ProfileColumn>,
}

impl Profile {
    /// Returns a profile with `version` and `columns`; [`crate::Codec::compile`] validates it.
    pub fn new(version: u32, columns: Vec<ProfileColumn>) -> Profile {
        Profile { version, columns }
    }
}

pub fn serialize_shared(profile: &Profile, out: &mut String) {
    out.push_str(r#"{"columns":["#);
    for (i, c) in profile.columns.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!(r#"{{"leaf":{}"#, c.leaf));
        if let Some(dict) = &c.dict {
            out.push_str(r#","dict":["#);
            for (j, entry) in dict.iter().enumerate() {
                if j > 0 {
                    out.push(',');
                }
                esc(entry, out);
            }
            out.push(']');
        }
        if let Some(grammar) = &c.grammar {
            out.push_str(r#","grammar":["#);
            for (j, token) in grammar.iter().enumerate() {
                if j > 0 {
                    out.push(',');
                }
                match token {
                    GrammarToken::Lit(lit) => {
                        out.push_str(r#"{"lit":"#);
                        esc(lit, out);
                        out.push('}');
                    }
                    GrammarToken::Num(num) => {
                        out.push_str(&format!(
                            r#"{{"num":{{"base":{},"len":{},"case":"#,
                            num.base, num.len
                        ));
                        esc(num.case.as_str(), out);
                        out.push_str("}}");
                    }
                }
            }
            out.push(']');
        }
        if let Some(derived) = &c.derived {
            out.push_str(&format!(
                r#","derived":{{"source":{},"values":["#,
                derived.source
            ));
            for (j, value) in derived.values.iter().enumerate() {
                if j > 0 {
                    out.push(',');
                }
                esc(value, out);
            }
            out.push_str("]}");
        }
        out.push('}');
    }
    out.push_str("]}");
}

/// Returns canonical JSON for wire major 1, `plan`, `ir`, and optional shared profile content.
/// Profile version is not serialized. Does not validate inputs; use
/// [`crate::Codec::compile`] first to validate them and bound the depth of `ir`.
pub fn serialize_artifact(ir: &Node, plan: Plan, profile: Option<&Profile>) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        r#"{{"wire":1,"plan":{{"layout":"{}","version":{}}},"ir":"#,
        plan.layout(),
        plan.version()
    ));
    serialize_node(ir, &mut out);
    if let Some(p) = profile {
        out.push_str(r#","profile":"#);
        serialize_shared(p, &mut out);
    }
    out.push('}');
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColumnRef {
    pub kind: &'static str,
    pub array: usize,
}

/// Spec 6.1: every columnar leaf in ordinal order, including its owning array.
pub fn enumerate_columns(ir: &Node) -> Vec<ColumnRef> {
    let mut out = Vec::new();
    let mut next_array = 0;
    walk_columns(ir, &mut out, &mut next_array);
    out
}

/// Columnar leaves under this node. A pure function of the subtree, so two schema
/// positions sharing one node still count the same — which is why column bases are
/// threaded positionally rather than looked up by node identity.
pub fn column_count(node: &Node) -> usize {
    let mut out = Vec::new();
    let mut next_array = 0;
    walk_columns(node, &mut out, &mut next_array);
    out.len()
}

fn walk_columns(node: &Node, out: &mut Vec<ColumnRef>, next_array: &mut usize) {
    match node {
        Node::Array { element, .. } => {
            if let Node::Struct(fields) = &**element {
                let mut leaves = Vec::new();
                let mut segs = Vec::new();
                if crate::codec::flatten_for_profile(fields, &mut segs, &mut leaves) {
                    let array = *next_array;
                    *next_array = next_array.saturating_add(1);
                    for kind in leaves {
                        out.push(ColumnRef { kind, array });
                    }
                    return;
                }
            }
            walk_columns(element, out, next_array);
        }
        Node::Nullable(inner) => walk_columns(inner, out, next_array),
        Node::Struct(fields) => {
            for f in fields {
                walk_columns(&f.ty, out, next_array);
            }
        }
        _ => {}
    }
}

pub fn validate_profile(ir: &Node, profile: &Profile) -> Result<()> {
    if profile.version != 1 && profile.version != 2 {
        return err(
            ErrorCode::Ir,
            format!("profile: unsupported profile version {}", profile.version),
        );
    }
    if profile.columns.is_empty() {
        return err(ErrorCode::Ir, "profile: shared.columns must be non-empty");
    }

    let schema_columns = enumerate_columns(ir);
    let mut previous = None;
    for column in &profile.columns {
        if column.leaf >= schema_columns.len() {
            return err(
                ErrorCode::Ir,
                format!(
                    "profile: leaf {} is not a column in this schema",
                    column.leaf
                ),
            );
        }
        if previous.is_some_and(|leaf| column.leaf <= leaf) {
            return err(
                ErrorCode::Ir,
                "profile: columns must be sorted by ascending leaf and unique",
            );
        }
        previous = Some(column.leaf);
        if schema_columns[column.leaf].kind != "string" {
            return err(
                ErrorCode::Ir,
                format!("profile: leaf {} is not a string column", column.leaf),
            );
        }

        if profile.version == 1 {
            if column.dict.is_none() || column.grammar.is_some() || column.derived.is_some() {
                return err(
                    ErrorCode::Ir,
                    "profile: version 1 columns must contain leaf and dict only",
                );
            }
        } else if column.dict.is_none() && column.grammar.is_none() && column.derived.is_none() {
            return err(
                ErrorCode::Ir,
                format!(
                    "profile: leaf {} must carry at least one of dict, grammar, or derived",
                    column.leaf
                ),
            );
        }

        if let Some(dict) = &column.dict {
            if dict.is_empty() || dict.len() > MAX_DICT_ENTRIES {
                return err(
                    ErrorCode::Ir,
                    format!(
                        "profile: leaf {}: a dictionary holds 1 to {MAX_DICT_ENTRIES} entries",
                        column.leaf
                    ),
                );
            }
            let mut seen = std::collections::HashSet::new();
            for entry in dict {
                if !seen.insert(entry) {
                    return err(
                        ErrorCode::Ir,
                        format!(
                            "profile: leaf {}: duplicate entry gives one value two codes",
                            column.leaf
                        ),
                    );
                }
            }
        }

        if let Some(grammar) = &column.grammar {
            if grammar.is_empty() || grammar.len() > 8 {
                return err(
                    ErrorCode::Ir,
                    format!(
                        "profile: leaf {}: grammar must hold 1 to 8 tokens",
                        column.leaf
                    ),
                );
            }
            let mut numeric = 0;
            let mut previous_literal = false;
            for token in grammar {
                match token {
                    GrammarToken::Lit(lit) => {
                        if lit.is_empty() {
                            return err(
                                ErrorCode::Ir,
                                format!("profile: leaf {}: literal token is empty", column.leaf),
                            );
                        }
                        if previous_literal {
                            return err(
                                ErrorCode::Ir,
                                format!("profile: leaf {}: grammar cannot contain adjacent literal tokens", column.leaf),
                            );
                        }
                        previous_literal = true;
                    }
                    GrammarToken::Num(num) => {
                        let cap = match num.base {
                            10 => 15,
                            16 => 13,
                            36 => 10,
                            _ => {
                                return err(
                                    ErrorCode::Ir,
                                    format!(
                                        "profile: leaf {}: grammar base must be 10, 16, or 36",
                                        column.leaf
                                    ),
                                )
                            }
                        };
                        if num.len == 0 || num.len > cap {
                            return err(
                                ErrorCode::Ir,
                                format!(
                                    "profile: leaf {}: grammar length must be between 1 and {cap} for base {}",
                                    column.leaf, num.base
                                ),
                            );
                        }
                        if num.base == 10 && num.case != GrammarCase::Lower {
                            return err(
                                ErrorCode::Ir,
                                format!(
                                    "profile: leaf {}: base 10 grammar case must be lower",
                                    column.leaf
                                ),
                            );
                        }
                        numeric += 1;
                        previous_literal = false;
                    }
                }
            }
            if numeric == 0 {
                return err(
                    ErrorCode::Ir,
                    format!(
                        "profile: leaf {}: grammar needs at least one numeric token",
                        column.leaf
                    ),
                );
            }
        }
    }

    let by_leaf: std::collections::HashMap<usize, &ProfileColumn> = profile
        .columns
        .iter()
        .map(|column| (column.leaf, column))
        .collect();
    for column in &profile.columns {
        let Some(derived) = &column.derived else {
            continue;
        };
        let Some(source_schema) = schema_columns.get(derived.source) else {
            return err(
                ErrorCode::Ir,
                format!(
                    "profile: leaf {}: derived source {} is not a string column",
                    column.leaf, derived.source
                ),
            );
        };
        if source_schema.kind != "string" {
            return err(
                ErrorCode::Ir,
                format!(
                    "profile: leaf {}: derived source {} is not a string column",
                    column.leaf, derived.source
                ),
            );
        }
        if derived.source >= column.leaf {
            return err(
                ErrorCode::Ir,
                format!(
                    "profile: leaf {}: derived source must be earlier than the target",
                    column.leaf
                ),
            );
        }
        if source_schema.array != schema_columns[column.leaf].array {
            return err(
                ErrorCode::Ir,
                format!(
                    "profile: leaf {}: derived source must belong to the same eligible array",
                    column.leaf
                ),
            );
        }
        let source_dict = by_leaf
            .get(&derived.source)
            .and_then(|source| source.dict.as_ref());
        let Some(source_dict) = source_dict else {
            return err(
                ErrorCode::Ir,
                format!(
                    "profile: leaf {}: derived source {} must have a dictionary in the profile",
                    column.leaf, derived.source
                ),
            );
        };
        if derived.values.len() != source_dict.len() {
            return err(
                ErrorCode::Ir,
                format!(
                    "profile: leaf {}: derived values length must equal source dictionary length {}",
                    column.leaf,
                    source_dict.len()
                ),
            );
        }
    }
    Ok(())
}

/// Returns the first 16 bytes of SHA-256 over `artifact`'s UTF-8 bytes.
/// Does not parse or validate the text; derive it locally with [`serialize_artifact`].
pub fn fingerprint_of(artifact: &str) -> [u8; 16] {
    let digest = Sha256::digest(artifact.as_bytes());
    let mut fp = [0u8; 16];
    fp.copy_from_slice(&digest[..16]);
    fp
}

/// Whether one element of this type always consumes at least one bit on the wire.
pub fn has_payload(node: &Node) -> bool {
    match node {
        Node::Literal(_) => false,
        Node::Struct(fields) => fields
            .iter()
            .any(|f| f.optional || f.nullable || has_payload(&f.ty)),
        Node::Array { length: None, .. } => true,
        Node::Array {
            element,
            length: Some(n),
        } => *n > 0 && has_payload(element),
        _ => true,
    }
}
