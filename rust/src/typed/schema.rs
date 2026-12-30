//! The schema of a type. Names live here and in the code the derive writes for it, so a program
//! that takes its fingerprint as a constant carries none of them.

use super::Typed;
use crate::ir::{Field, Named, Node};
use std::any::TypeId;

struct Shape {
    id: TypeId,
    name: &'static str,
    node: Node,
    uses: usize,
}

/// The structs and enums met while a schema is built.
///
/// A type met more than once becomes a definition. That is what a type that contains itself
/// needs, and it keeps a schema from repeating a type at every place that uses it.
#[derive(Default)]
pub struct Shapes {
    list: Vec<Shape>,
    /// The names that the structs around a flattened one keep for themselves.
    pub(super) taken: Vec<&'static str>,
}

impl Shapes {
    /// The schema of `T`, built on the first call and referred to by number for now.
    #[doc(hidden)]
    pub fn named<T: Typed>(
        &mut self,
        name: &'static str,
        build: impl FnOnce(&mut Shapes) -> Node,
    ) -> Node {
        let id = TypeId::of::<T>();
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
                let number: usize = number.parse().unwrap_or_default();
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
pub(super) fn schema<T: Typed>() -> Node {
    let mut shapes = Shapes::default();
    let root = T::node(&mut shapes);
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
