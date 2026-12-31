#![cfg(all(feature = "derive", feature = "serde_json"))]
//! Enums that serde writes in its default form, and hyperfly with a tag of its own.

mod typed;

use hyperfly_core::typed::{Encode, Typed, TypedCodec};
use hyperfly_core::{Field, Limits, Named, Node};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use typed::{dynamic, round_trip};

/// The same types twice: in `own` with a tag of hyperfly alone, in `twin` with one of serde.
/// Names are equal too, because they are part of a schema.
macro_rules! both {
    ($form:meta, $twin:meta, { $($items:tt)* }) => {
        mod own {
            use super::*;
            both!(@items $form, $($items)*);
        }
        mod twin {
            use super::*;
            both!(@items $twin, $($items)*);
        }
    };
    (@items $form:meta, $(#[$rest:meta])* enum $name:ident { $($body:tt)* } $($code:tt)*) => {
        #[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
        #[$form]
        $(#[$rest])*
        pub enum $name { $($body)* }
        $($code)*
    };
}

/// `own` holds values that serde writes as `stored`, and `twin` the same ones with a tag of serde.
/// Both have one schema and give the same bytes, each reads what the other wrote, and serde still
/// reads and writes the first in its default form.
fn same_message<A, B>(own: Vec<A>, twin: Vec<B>, stored: Vec<Value>)
where
    A: Typed + Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug,
    B: Typed + Serialize + PartialEq + std::fmt::Debug,
{
    assert_eq!(TypedCodec::<A>::schema(), TypedCodec::<B>::schema());
    assert_eq!((own.len(), twin.len()), (stored.len(), stored.len()));
    let owns = TypedCodec::<A>::new(Limits::default()).unwrap();
    let twins = TypedCodec::<B>::new(Limits::default()).unwrap();
    for ((own, twin), stored) in own.iter().zip(&twin).zip(&stored) {
        // The header has the fingerprint.
        let bytes = owns.encode(own).unwrap();
        assert_eq!(bytes, twins.encode(twin).unwrap());
        assert_eq!(owns.decode(&bytes).unwrap(), *own);
        assert_eq!(twins.decode(&bytes).unwrap(), *twin);
        assert_eq!(serde_json::to_value(own).unwrap(), *stored);
        assert_eq!(serde_json::from_value::<A>(stored.clone()).unwrap(), *own);
        // A peer reads the JSON serde has for the twin.
        round_trip(twin);
    }
    let all = TypedCodec::<Vec<A>>::new(Limits::default()).unwrap();
    let bytes = all.encode(&own).unwrap();
    let twins = TypedCodec::<Vec<B>>::new(Limits::default()).unwrap();
    assert_eq!(bytes, twins.encode(&twin).unwrap());
    assert_eq!(all.decode(&bytes).unwrap(), own);
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Point {
    x: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    y: Option<f64>,
}

fn point(x: f64) -> Point {
    Point { x, y: None }
}

mod with_content {
    use super::*;

    both!(
        hyperfly(tag = "type", content = "value"),
        serde(tag = "type", content = "value"),
        {
            #[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
            enum Change {
                LumMod(f64),
                Name(Option<String>),
                Point(Point),
                Any(Value),
                Pair(f64, f64),
                Styled {
                    // The name of the tag is free below `value`.
                    r#type: u8,
                    #[serde(default, skip_serializing_if = "Option::is_none")]
                    font_name: Option<String>,
                    #[serde(flatten)]
                    point: Point,
                },
                #[serde(rename_all = "kebab-case")]
                Nested {
                    inner_changes: Vec<Change>,
                },
                Inner(Box<Change>),
                #[serde(rename = "gray")]
                Unit,
            }

            pub fn values() -> Vec<Change> {
                vec![
                    Change::LumMod(0.5),
                    Change::Name(Some("n".into())),
                    Change::Name(None),
                    Change::Point(point(1.5)),
                    Change::Any(json!({"a": [1, null]})),
                    Change::Pair(1.5, 2.5),
                    Change::Styled {
                        r#type: 1,
                        font_name: None,
                        point: point(1.5),
                    },
                    Change::Nested {
                        inner_changes: vec![Change::Unit, Change::LumMod(1.5)],
                    },
                    Change::Inner(Box::new(Change::Inner(Box::new(Change::Unit)))),
                    Change::Unit,
                ]
            }
        }
    );

    #[test]
    fn every_kind_of_variant_is_that_of_the_twin() {
        let stored = vec![
            json!({"lumMod": 0.5}),
            json!({"name": "n"}),
            json!({"name": null}),
            json!({"point": {"x": 1.5}}),
            json!({"any": {"a": [1, null]}}),
            json!({"pair": [1.5, 2.5]}),
            json!({"styled": {"type": 1, "x": 1.5}}),
            json!({"nested": {"inner-changes": ["gray", {"lumMod": 1.5}]}}),
            json!({"inner": {"inner": "gray"}}),
            json!("gray"),
        ];
        same_message(own::values(), twin::values(), stored);
    }
}

mod with_a_tag_alone {
    use super::*;

    both!(hyperfly(tag = "type"), serde(tag = "type"), {
        #[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
        enum Source {
            Point(Point),
            LineBreak {
                line_kind: String,
                #[serde(default, skip_serializing_if = "Vec::is_empty")]
                below: Vec<Source>,
            },
            Nothing,
        }

        pub fn values() -> Vec<Source> {
            let line = |below| Source::LineBreak {
                line_kind: "page".into(),
                below,
            };
            vec![
                Source::Point(point(1.5)),
                line(vec![]),
                line(vec![Source::Nothing, line(vec![])]),
                Source::Nothing,
            ]
        }
    });

    #[test]
    fn every_kind_of_variant_is_that_of_the_twin() {
        let stored = vec![
            json!({"point": {"x": 1.5}}),
            json!({"lineBreak": {"lineKind": "page"}}),
            json!({"lineBreak": {"lineKind": "page", "below": [
                "nothing",
                {"lineBreak": {"lineKind": "page"}},
            ]}}),
            json!("nothing"),
        ];
        same_message(own::values(), twin::values(), stored);
    }
}

mod names_alone {
    use super::*;

    both!(hyperfly(tag = "type"), serde(tag = "type"), {
        enum Break {
            Page,
            Column,
        }

        pub fn values() -> Vec<Break> {
            vec![Break::Page, Break::Column]
        }
    });

    #[test]
    fn an_enum_of_names_is_a_union_as_well() {
        let stored = vec![json!("Page"), json!("Column")];
        same_message(own::values(), twin::values(), stored);
    }
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[hyperfly(tag = "type", content = "value")]
enum Run {
    Text(String),
    Field(String),
}

#[test]
fn a_peer_sees_the_tag_and_stored_json_does_not() {
    let variant = |name: &str| Named {
        name: name.into(),
        ty: Node::Struct(vec![Field {
            name: "value".into(),
            ty: Node::Str,
            optional: false,
            nullable: false,
        }]),
    };
    let expected = Node::Union {
        tag: "type".into(),
        variants: vec![variant("text"), variant("field")],
    };
    assert_eq!(TypedCodec::<Run>::schema(), expected);

    let stored = r#"[{"text":"Total: "},{"field":"VALUE"}]"#;
    let runs: Vec<Run> = serde_json::from_str(stored).unwrap();
    let limits = Limits::default();
    let codec = TypedCodec::<Vec<Run>>::new(limits.clone()).unwrap();
    let bytes = codec.encode(&runs).unwrap();
    let peer = dynamic::<Vec<Run>>(&limits).decode(&bytes).unwrap();
    assert_eq!(
        typed::json(&peer),
        json!([{"type": "text", "value": "Total: "}, {"type": "field", "value": "VALUE"}])
    );
    let back = codec.decode(&bytes).unwrap();
    assert_eq!(back, runs);
    assert_eq!(serde_json::to_string(&back).unwrap(), stored);
}

#[test]
fn a_type_that_is_only_written_has_the_schema_of_the_one_that_reads() {
    #[derive(Encode, Serialize)]
    #[serde(rename_all = "camelCase")]
    #[hyperfly(tag = "type", content = "value", name = "Run")]
    enum RunRef<'a> {
        Text(&'a str),
        Field(&'a str),
    }
    let borrowed = [RunRef::Text("Total: "), RunRef::Field("VALUE")];
    let owned = vec![Run::Text("Total: ".into()), Run::Field("VALUE".into())];
    let written = TypedCodec::<[RunRef; 2]>::new(Limits::default()).unwrap();
    assert_eq!(TypedCodec::<RunRef>::schema(), TypedCodec::<Run>::schema());
    let read = TypedCodec::<[Run; 2]>::new(Limits::default()).unwrap();
    let bytes = written.encode(&borrowed).unwrap();
    assert_eq!(read.decode(&bytes).unwrap().as_slice(), owned);
    assert_eq!(
        serde_json::to_value(&borrowed).unwrap(),
        json!([{"text": "Total: "}, {"field": "VALUE"}])
    );
}
