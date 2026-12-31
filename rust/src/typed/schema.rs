//! The schema of a type. Names live here and in the code the derive writes for it, so a program
//! that takes its fingerprint as a constant carries none of them.

use super::Encode;
use crate::ir::{Field, Named, Node};
use std::any::TypeId;
use std::marker::PhantomData;

struct Shape {
    id: TypeId,
    name: &'static str,
    node: Node,
    uses: usize,
}

/// The [`Encode::Identity`] of a type like `Kind` that holds a type with the identity `T`.
pub struct Of<Kind, T>(PhantomData<(Kind, T)>);

/// The structs and enums met while a schema is built.
///
/// A type met more than once becomes a definition. That is what a type that contains itself
/// needs, and it keeps a schema from repeating a type at every place that uses it.
#[derive(Default)]
pub struct Shapes {
    list: Vec<Shape>,
    /// The wrappers that are being built, by type.
    open: Vec<TypeId>,
    /// The names that the structs around a flattened one keep for themselves.
    pub(super) taken: Vec<&'static str>,
}

impl Shapes {
    /// The schema of `T`, built on the first call and referred to by number for now.
    #[doc(hidden)]
    pub fn named<T: Encode>(
        &mut self,
        name: &'static str,
        build: impl FnOnce(&mut Shapes) -> Node,
    ) -> Node {
        let id = TypeId::of::<T::Identity>();
        let number = match self.list.iter().position(|shape| shape.id == id) {
            Some(number) => number,
            None => {
                let number = self.list.len();
                self.list.push(Shape {
                    id,
                    name,
                    node: Node::Bool,
                    uses: 0,
                });
                self.list[number].node = build(self);
                number
            }
        };
        self.list[number].uses += 1;
        Node::Ref(number.to_string())
    }

    /// The schema of a type that is written as another one: a newtype, or a type with a
    /// conversion. It needs no definition of its own unless it contains itself.
    #[doc(hidden)]
    pub fn wrapper<T: Encode>(
        &mut self,
        name: &'static str,
        build: impl FnOnce(&mut Shapes) -> Node,
    ) -> Node {
        let id = TypeId::of::<T::Identity>();
        let known = |shapes: &Shapes| shapes.list.iter().position(|shape| shape.id == id);
        if known(self).is_none() && self.open.contains(&id) {
            self.list.push(Shape {
                id,
                name,
                node: Node::Bool,
                uses: 0,
            });
        }
        if let Some(number) = known(self) {
            self.list[number].uses += 1;
            return Node::Ref(number.to_string());
        }
        self.open.push(id);
        let node = build(self);
        self.open.pop();
        match known(self) {
            None => node,
            Some(number) => {
                self.list[number].node = node;
                self.list[number].uses += 1;
                Node::Ref(number.to_string())
            }
        }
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
        for shape in &self.list {
            let name = (shape.uses > 1).then(|| {
                let mut name = shape.name.to_owned();
                let mut number = 2;
                while taken.contains(&Some(name.clone())) {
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

/// The schema of `T`.
pub(super) fn schema<T: Encode>() -> Node {
    let mut shapes = Shapes::default();
    let root = T::node(&mut shapes);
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
        return root;
    }
    Node::Defs {
        defs,
        root: Box::new(root),
    }
}
