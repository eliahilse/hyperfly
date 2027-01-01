//! The schema of a type, built from its [`Shape`]. Names of fields and types live only in that data, so
//! a program that takes its fingerprint as a constant carries none of them.

use super::shape::{ForSchema, Get, Kind, Name, Record, Shape, Union, Variant, Wrapper};
use super::table::{NULLABLE, OPTIONAL};
use super::Encode;
use crate::ir::{Field, Named, Node};
use crate::wire::{Error, ErrorCode, Result};
use std::any::TypeId;
use std::marker::PhantomData;

/// A named type that has been met.
struct Met {
    id: TypeId,
    name: &'static str,
    node: Node,
    uses: usize,
}

/// The [`Encode::Identity`] of a type like `Kind` that holds a type with the identity `T`.
pub struct Of<Kind, T>(PhantomData<(Kind, T)>);

/// What comes with a type that says its own name.
pub struct Said {
    /// What Rust calls it.
    rust: fn() -> &'static str,
    /// Makes one definition of the types that say the same name. It is reached only through a type
    /// that says one, so that no other program carries it.
    merge: fn(&mut Shapes, &Node) -> Result<()>,
}

impl Said {
    /// What comes with `T`.
    pub const fn of<T>() -> Said {
        Said {
            rust: std::any::type_name::<T>,
            merge: Shapes::merge,
        }
    }
}

/// The structs and enums met while a schema is built.
///
/// A type met more than once becomes a definition. That is what a type that contains itself
/// needs, and it keeps a schema from repeating a type at every place that uses it.
#[derive(Default)]
struct Shapes {
    list: Vec<Met>,
    /// The wrappers that are being built, by type.
    open: Vec<TypeId>,
    /// The types that say their own name: their number and what Rust calls them.
    said: Vec<(usize, &'static str)>,
    /// [`Said::merge`], once a type has said its name.
    merge: Option<fn(&mut Shapes, &Node) -> Result<()>>,
}

impl Shapes {
    /// The schema of a type.
    fn node(&mut self, shape: &'static Shape) -> Node {
        match shape {
            Shape::Bool => Node::Bool,
            Shape::Float | Shape::Single | Shape::Number => Node::Float64,
            Shape::Str => Node::Str,
            Shape::Bytes => Node::Bytes,
            Shape::Json => Node::Json,
            Shape::Unsigned(bits, bounded) => Node::Int {
                min: Some(0),
                max: bounded.then(|| (1 << bits) - 1),
            },
            // No bounds: a `min` would make every small number long on the wire, and the reader
            // checks the range of the type anyway.
            Shape::Signed(_) => Node::Int {
                min: None,
                max: None,
            },
            Shape::Option(inner, true) => self.node(inner()),
            Shape::Option(inner, false) => Node::Nullable(Box::new(self.node(inner()))),
            Shape::List(element) => Node::Array {
                element: Box::new(self.node(element())),
                length: None,
            },
            Shape::Fixed(element, length) => Node::Array {
                element: Box::new(self.node(element())),
                length: Some(*length as u64),
            },
            Shape::Map(value) => Node::Map(Box::new(self.node(value()))),
            Shape::Wrapper(Some(name), wrapper) => self.wrapper(name, wrapper),
            Shape::Struct(Some(name), _)
            | Shape::Members(Some(name), ..)
            | Shape::Union(Some(name), _)
            | Shape::OneOf(Some(name), _) => self.named(name, shape),
            shape => self.body(shape),
        }
    }

    /// The schema of a struct field, whose flags say what an `Option` would.
    fn field(&mut self, ty: Get) -> Node {
        let mut shape = ty();
        loop {
            match shape {
                Shape::Wrapper(_, wrapper) if matches!(wrapper.kind, Kind::Field) => {
                    shape = (wrapper.inner)();
                }
                Shape::Option(inner, _) => return self.node(inner()),
                _ => return self.node(shape),
            }
        }
    }

    /// The schema of a named type, without its name.
    fn body(&mut self, shape: &'static Shape) -> Node {
        match shape {
            Shape::Wrapper(_, wrapper) => self.node((wrapper.inner)()),
            Shape::Struct(_, record) => self.record(record),
            Shape::Members(_, names, _) => {
                Node::Enum(names.iter().map(|name| (*name).to_owned()).collect())
            }
            Shape::Union(_, union) => self.union(union),
            Shape::OneOf(_, variants) => {
                Node::OneOf(variants.iter().map(|it| self.variant(it)).collect())
            }
            _ => Node::Bool,
        }
    }

    fn record(&mut self, record: &'static Record) -> Node {
        let fields = record.names.iter().zip(record.types);
        let fields = fields.zip(record.table.entries);
        Node::Struct(
            fields
                .map(|((name, ty), flags)| Field {
                    name: (*name).to_owned(),
                    ty: self.field(*ty),
                    optional: flags & OPTIONAL != 0,
                    nullable: flags & NULLABLE != 0,
                })
                .collect(),
        )
    }

    fn variant(&mut self, variant: &'static Variant) -> Node {
        match variant {
            Variant::Unit => Node::Struct(Vec::new()),
            Variant::One(ty) => self.node(ty()),
            Variant::Record(record) => self.record(record),
        }
    }

    fn union(&mut self, union: &'static Union) -> Node {
        let variants = union.names.iter().zip(union.variants);
        Node::Union {
            tag: union.tag.to_owned(),
            variants: variants
                .map(|(name, variant)| Named {
                    name: (*name).to_owned(),
                    ty: match variant {
                        Variant::Unit => self.variant(variant),
                        _ if union.content.is_empty() => self.variant(variant),
                        _ => self.held(union.content, variant),
                    },
                })
                .collect(),
        }
    }

    /// The struct of a variant that stands in the field `content`. It may be missing or null when
    /// the variant holds an `Option`.
    fn held(&mut self, content: &str, variant: &'static Variant) -> Node {
        let (ty, null) = match variant {
            Variant::One(ty) => (self.field(*ty), ty().null()),
            _ => (self.variant(variant), None),
        };
        Node::Struct(vec![Field {
            name: content.to_owned(),
            ty,
            optional: null.is_some(),
            nullable: null == Some(false),
        }])
    }

    /// The number of a named type, if it has been met.
    fn number(&self, id: TypeId) -> Option<usize> {
        self.list.iter().position(|met| met.id == id)
    }

    fn meet(&mut self, id: TypeId, name: &'static Name) -> usize {
        self.list.push(Met {
            id,
            name: name.text,
            node: Node::Bool,
            uses: 0,
        });
        self.list.len() - 1
    }

    /// Counts a use of the type `number`, which is referred to by that number for now.
    fn refer(&mut self, number: usize, name: &'static Name) -> Node {
        self.list[number].uses += 1;
        if let Some(said) = name.said {
            if !self.said.iter().any(|(said, _)| *said == number) {
                self.said.push((number, (said.rust)()));
                self.merge = Some(said.merge);
            }
        }
        Node::Ref(number.to_string())
    }

    /// The schema of a struct or enum, built on the first call.
    fn named(&mut self, name: &'static Name, shape: &'static Shape) -> Node {
        let id = (name.id)();
        let number = match self.number(id) {
            Some(number) => number,
            None => {
                let number = self.meet(id, name);
                self.list[number].node = self.body(shape);
                number
            }
        };
        self.refer(number, name)
    }

    /// The schema of a type that is written as another one: a newtype, or a type with a
    /// conversion. It needs no definition of its own unless it contains itself.
    fn wrapper(&mut self, name: &'static Name, wrapper: &'static Wrapper) -> Node {
        let id = (name.id)();
        if self.number(id).is_none() && self.open.contains(&id) {
            self.meet(id, name);
        }
        if let Some(number) = self.number(id) {
            return self.refer(number, name);
        }
        self.open.push(id);
        let node = self.node((wrapper.inner)());
        self.open.pop();
        match self.number(id) {
            None => node,
            Some(number) => {
                self.list[number].node = node;
                self.refer(number, name)
            }
        }
    }

    /// Makes the types that say the same name second names of the first one of them. When their
    /// schemas differ, they stay two definitions of one name, which no schema may have.
    fn merge(&mut self, root: &Node) -> Result<()> {
        self.said.sort_unstable();
        let mut result = Ok(());
        for at in 1..self.said.len() {
            for before in 0..at {
                let ((first, one), (second, other)) = (self.said[before], self.said[at]);
                let name = self.list[first].name;
                if name != self.list[second].name || self.target(first) == self.target(second) {
                    continue;
                }
                let [first_ref, second_ref] =
                    [first, second].map(|number| Node::Ref(number.to_string()));
                if self.equal(&first_ref, &second_ref, &mut Vec::new()) {
                    self.list[second].node = first_ref;
                    break;
                }
                let message = [
                    "the types `",
                    one,
                    "` and `",
                    other,
                    "` both say that their name is `",
                    name,
                    "`, and have different schemas",
                ];
                result = Err(Error::new(ErrorCode::Ir, message.concat()));
            }
        }
        for shape in &mut self.list {
            shape.uses = 0;
        }
        self.count(root);
        if result.is_err() {
            for (number, _) in &self.said {
                self.list[*number].uses = 2;
            }
        }
        result
    }

    /// Whether two nodes are one schema, whatever the types in them are called. Two shapes that are
    /// being compared count as equal inside themselves.
    fn equal(&self, left: &Node, right: &Node, seen: &mut Vec<[usize; 2]>) -> bool {
        let number = |node: &Node| match node {
            Node::Ref(number) => number.parse().ok().map(|number| self.target(number)),
            _ => None,
        };
        let pair = [number(left), number(right)];
        if let [Some(left), Some(right)] = pair {
            if left == right || seen.contains(&[left, right]) {
                return true;
            }
            seen.push([left, right]);
        }
        let node = |number: Option<usize>, node| match number {
            Some(number) => &self.list[number].node,
            None => node,
        };
        match (node(pair[0], left), node(pair[1], right)) {
            // A wrapper of nothing but itself.
            (Node::Ref(_), _) | (_, Node::Ref(_)) => false,
            (Node::Nullable(left), Node::Nullable(right)) | (Node::Map(left), Node::Map(right)) => {
                self.equal(left, right, seen)
            }
            (
                Node::Array { element, length },
                Node::Array {
                    element: other,
                    length: size,
                },
            ) => length == size && self.equal(element, other, seen),
            (Node::Struct(left), Node::Struct(right)) => {
                left.len() == right.len()
                    && left.iter().zip(right).all(|(left, right)| {
                        left.name == right.name
                            && left.optional == right.optional
                            && left.nullable == right.nullable
                            && self.equal(&left.ty, &right.ty, seen)
                    })
            }
            (
                Node::Union { tag, variants },
                Node::Union {
                    tag: other,
                    variants: others,
                },
            ) => {
                tag == other
                    && variants.len() == others.len()
                    && variants.iter().zip(others).all(|(left, right)| {
                        left.name == right.name && self.equal(&left.ty, &right.ty, seen)
                    })
            }
            (Node::OneOf(left), Node::OneOf(right)) => {
                left.len() == right.len()
                    && left
                        .iter()
                        .zip(right)
                        .all(|(left, right)| self.equal(left, right, seen))
            }
            (left, right) => left == right,
        }
    }

    /// Counts the uses of every shape that `node` leads to.
    fn count(&mut self, node: &Node) {
        match node {
            Node::Ref(number) => {
                let number: usize = number.parse().unwrap_or_default();
                self.list[number].uses += 1;
                if self.list[number].uses == 1 {
                    let node = self.list[number].node.clone();
                    self.count(&node);
                }
            }
            Node::Nullable(inner) | Node::Map(inner) | Node::Array { element: inner, .. } => {
                self.count(inner);
            }
            Node::Struct(fields) => fields.iter().for_each(|field| self.count(&field.ty)),
            Node::Union { variants, .. } => {
                variants.iter().for_each(|variant| self.count(&variant.ty));
            }
            Node::OneOf(variants) => variants.iter().for_each(|variant| self.count(variant)),
            _ => {}
        }
    }

    /// Whether two shapes may have one name: both say it, and [`Self::merge`] has refused them.
    fn clash(&self, one: usize, other: usize) -> bool {
        let said = |number| self.said.iter().any(|(said, _)| *said == number);
        said(one) && said(other)
    }

    /// The shape a number stands for. A recursive wrapper of a struct is that struct under a
    /// second name, and a definition may not be a mere reference to another.
    fn target(&self, number: usize) -> usize {
        let mut target = number;
        // A wrapper of nothing but itself leads in a circle, which the schema check refuses.
        for _ in 0..self.list.len() {
            match &self.list[target].node {
                Node::Ref(next) => target = next.parse().unwrap_or(target),
                _ => return target,
            }
        }
        number
    }

    /// Counts the uses of every second name for the shape behind it.
    fn join(&mut self) {
        for number in 0..self.list.len() {
            let target = self.target(number);
            if target != number {
                // The name itself was one use of its target.
                let uses = std::mem::take(&mut self.list[number].uses);
                self.list[target].uses += uses.saturating_sub(1);
            }
        }
    }

    /// A name for every type that becomes a definition: its own, numbered from the second type of
    /// that name on. It follows from the schema alone, not from where the types are declared.
    fn names(&self) -> Vec<Option<String>> {
        let mut taken: Vec<Option<String>> = Vec::new();
        for (at, shape) in self.list.iter().enumerate() {
            let name = (shape.uses > 1).then(|| {
                let mut name = shape.name.to_owned();
                let mut number = 2;
                while (taken.iter().enumerate())
                    .any(|(other, taken)| taken.as_ref() == Some(&name) && !self.clash(other, at))
                {
                    name = format!("{}{number}", shape.name);
                    number += 1;
                }
                name
            });
            taken.push(name);
        }
        taken
    }

    /// Replaces the numbers in `node` by definition names, or by the type itself where it is used
    /// only once.
    fn settle(&mut self, node: Node, names: &[Option<String>]) -> Node {
        let mut one = |node: Box<Node>| Box::new(self.settle(*node, names));
        match node {
            Node::Ref(number) => {
                let number = self.target(number.parse().unwrap_or_default());
                match &names[number] {
                    Some(name) => Node::Ref(name.clone()),
                    None => {
                        let node = std::mem::replace(&mut self.list[number].node, Node::Bool);
                        self.settle(node, names)
                    }
                }
            }
            Node::Nullable(inner) => Node::Nullable(one(inner)),
            Node::Map(value) => Node::Map(one(value)),
            Node::Array { element, length } => Node::Array {
                element: one(element),
                length,
            },
            Node::Struct(fields) => Node::Struct(
                fields
                    .into_iter()
                    .map(|field| Field {
                        ty: self.settle(field.ty, names),
                        ..field
                    })
                    .collect(),
            ),
            Node::Union { tag, variants } => Node::Union {
                tag,
                variants: variants
                    .into_iter()
                    .map(|variant| Named {
                        ty: self.settle(variant.ty, names),
                        ..variant
                    })
                    .collect(),
            },
            Node::OneOf(variants) => Node::OneOf(
                variants
                    .into_iter()
                    .map(|variant| self.settle(variant, names))
                    .collect(),
            ),
            node => node,
        }
    }
}

/// The schema of `T`, and why it is not a valid one if types in it cannot agree on a name.
pub(super) fn schema<T: Encode>() -> (Node, Result<()>) {
    let mut shapes = Shapes::default();
    let root = shapes.node(T::hyperfly_shape::<ForSchema>());
    let result = match shapes.merge {
        Some(merge) => merge(&mut shapes, &root),
        None => Ok(()),
    };
    shapes.join();
    let names = shapes.names();
    let root = shapes.settle(root, &names);
    let mut defs = Vec::new();
    for (number, name) in names.iter().enumerate() {
        if let Some(name) = name {
            let node = std::mem::replace(&mut shapes.list[number].node, Node::Bool);
            defs.push(Named {
                name: name.clone(),
                ty: shapes.settle(node, &names),
            });
        }
    }
    if defs.is_empty() {
        return (root, result);
    }
    let root = Box::new(root);
    (Node::Defs { defs, root }, result)
}
