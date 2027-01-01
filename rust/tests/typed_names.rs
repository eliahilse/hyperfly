#![cfg(feature = "derive")]
//! `#[hyperfly(name = "…")]`: what a type is called where a schema makes it a definition.

use hyperfly_core::typed::{Encode, Typed, TypedCodec};
use hyperfly_core::{Codec, CompileOptions, ErrorCode, Limits, Node, Plan};
use std::fmt::Debug;

/// The names of the definitions, once the schema has been accepted.
fn definitions<T: Encode>() -> Vec<String> {
    TypedCodec::<T>::new(Limits::default()).unwrap();
    match TypedCodec::<T>::schema() {
        Node::Defs { defs, .. } => defs.into_iter().map(|def| def.name).collect(),
        _ => Vec::new(),
    }
}

/// Reads as an `O` what is written as a `B`, with the envelope that compares the fingerprints.
fn across<B: Encode, O: Typed + PartialEq + Debug>(borrowed: &B, owned: &O) {
    let (writer, reader) = (
        TypedCodec::<B>::new(Limits::default()).unwrap(),
        TypedCodec::<O>::new(Limits::default()).unwrap(),
    );
    assert_eq!(writer.fingerprint(), reader.fingerprint());
    let bytes = writer.encode(borrowed).unwrap();
    assert_eq!(reader.decode(&bytes).unwrap(), *owned);
    assert_eq!(reader.encode(owned).unwrap(), bytes);
}

/// Contains itself, and a type that it uses twice.
#[derive(Typed, Debug, PartialEq, Clone, Default)]
struct Paragraph {
    text: String,
    first: Span,
    last: Span,
    children: Vec<Paragraph>,
}

#[derive(Typed, Debug, PartialEq, Clone, Default)]
struct Span {
    from: u32,
    to: u32,
}

#[derive(Encode)]
#[hyperfly(name = "Paragraph")]
struct ParagraphRef<'a> {
    text: &'a str,
    first: SpanRef<'a>,
    last: SpanRef<'a>,
    children: Vec<ParagraphRef<'a>>,
}

#[derive(Encode)]
#[hyperfly(name = "Span")]
struct SpanRef<'a> {
    from: &'a u32,
    to: &'a u32,
}

#[test]
fn a_borrowed_writer_and_an_owned_reader_agree() {
    assert_eq!(definitions::<Paragraph>(), ["Paragraph", "Span"]);
    assert_eq!(definitions::<ParagraphRef>(), ["Paragraph", "Span"]);
    let span = |from, to| Span { from, to };
    let owned = Paragraph {
        text: "a".into(),
        first: span(1, 2),
        last: span(3, 4),
        children: vec![Paragraph::default()],
    };
    fn borrow(paragraph: &Paragraph) -> ParagraphRef<'_> {
        let Paragraph { first, last, .. } = paragraph;
        ParagraphRef {
            text: &paragraph.text,
            first: SpanRef {
                from: &first.from,
                to: &first.to,
            },
            last: SpanRef {
                from: &last.from,
                to: &last.to,
            },
            children: paragraph.children.iter().map(borrow).collect(),
        }
    }
    across(&borrow(&owned), &owned);
    // Without the attribute the names of the Rust types are in the fingerprint.
    #[derive(Encode)]
    struct Unnamed<'a> {
        next: Option<&'a Unnamed<'a>>,
    }
    #[derive(Typed)]
    struct Renamed {
        next: Option<Box<Renamed>>,
    }
    let one = TypedCodec::<Unnamed>::new(Limits::default()).unwrap();
    let other = TypedCodec::<Renamed>::new(Limits::default()).unwrap();
    assert_ne!(one.fingerprint(), other.fingerprint());
    let value = Renamed { next: None };
    assert!(value.next.is_none());
    one.encode(&Unnamed { next: None }).unwrap();
}

/// A list of itself, which is a definition although it is no struct.
#[derive(Typed, Debug, PartialEq, Clone)]
struct Tree(Vec<Tree>);

#[derive(Encode)]
#[hyperfly(name = "Tree")]
struct TreeRef<'a>(&'a [TreeRef<'a>]);

#[derive(Typed, Debug, PartialEq, Clone)]
#[serde(tag = "op")]
enum Step {
    Say { text: String },
    All { steps: Vec<Step> },
}

#[derive(Encode)]
#[serde(tag = "op")]
#[hyperfly(name = "Step")]
enum StepRef<'a> {
    Say { text: &'a str },
    All { steps: &'a [StepRef<'a>] },
}

#[test]
fn every_kind_of_type_can_say_its_name() {
    across(&TreeRef(&[TreeRef(&[])]), &Tree(vec![Tree(vec![])]));
    let steps = [StepRef::Say { text: "a" }, StepRef::All { steps: &[] }];
    let owned = vec![Step::Say { text: "a".into() }, Step::All { steps: vec![] }];
    across(&StepRef::All { steps: &steps }, &Step::All { steps: owned });
}

/// Says the name that the type has in Rust, so that both can stand in one schema.
#[derive(Typed, Debug, PartialEq, Clone)]
#[hyperfly(name = "Line")]
struct Line {
    span: Span,
    next: Option<Box<Line>>,
}

#[derive(Encode)]
#[hyperfly(name = "Line")]
struct LineRef<'a> {
    span: &'a Span,
    next: Option<&'a LineRef<'a>>,
}

#[test]
fn two_types_of_one_name_are_one_definition() {
    #[derive(Encode)]
    struct Mixed<'a> {
        owned: &'a [Line],
        borrowed: LineRef<'a>,
    }
    #[derive(Typed, Debug, PartialEq)]
    struct Owned {
        owned: Vec<Line>,
        borrowed: Line,
    }
    assert_eq!(definitions::<Mixed>(), ["Line"]);
    let span = Span { from: 1, to: 2 };
    let line = Line {
        span: span.clone(),
        next: None,
    };
    let last = LineRef {
        span: &span,
        next: None,
    };
    let mixed = Mixed {
        owned: &[line.clone(), line.clone()],
        borrowed: LineRef {
            span: &span,
            next: Some(&last),
        },
    };
    let owned = Owned {
        owned: vec![line.clone(), line.clone()],
        borrowed: Line {
            span: span.clone(),
            next: Some(Box::new(line)),
        },
    };
    across(&mixed, &owned);
}

#[test]
fn two_schemas_of_one_name_are_refused() {
    mod other {
        use super::*;
        #[derive(Typed)]
        #[hyperfly(name = "Line")]
        pub struct Row {
            pub span: Span,
            pub next: Option<Box<Row>>,
            pub width: u8,
        }
    }
    #[derive(Typed)]
    #[allow(dead_code)]
    struct Both {
        line: Line,
        row: other::Row,
    }
    let error = TypedCodec::<Both>::new(Limits::default()).unwrap_err();
    assert_eq!(error.code(), ErrorCode::Ir);
    let message = error.message();
    for part in ["typed_names::Line`", "other::Row`", "`Line`"] {
        assert!(message.contains(part), "{message}");
    }
    // The schema by itself is refused as well.
    let options = CompileOptions::new().with_plan(Plan::Pooled);
    let error = Codec::compile(TypedCodec::<Both>::schema(), options).unwrap_err();
    assert_eq!(error.code(), ErrorCode::Ir);

    // Used once each, the two are no definitions yet, and are refused all the same.
    #[derive(Typed)]
    #[hyperfly(name = "Point")]
    #[allow(dead_code)]
    struct A {
        x: u8,
    }
    #[derive(Typed)]
    #[hyperfly(name = "Point")]
    #[allow(dead_code)]
    struct B {
        x: u16,
    }
    #[derive(Typed)]
    #[allow(dead_code)]
    struct Points {
        a: A,
        b: B,
    }
    let error = TypedCodec::<Points>::new(Limits::default()).unwrap_err();
    assert_eq!(error.code(), ErrorCode::Ir);
}

#[test]
fn a_name_that_one_type_says_is_numbered_like_any_other() {
    #[derive(Typed)]
    #[hyperfly(name = "Span")]
    #[allow(dead_code)]
    struct Range {
        start: u32,
    }
    #[derive(Typed)]
    #[allow(dead_code)]
    struct Holder {
        spans: Vec<Span>,
        span: Span,
        ranges: Vec<Range>,
        range: Range,
    }
    assert_eq!(definitions::<Holder>(), ["Span", "Span2"]);
}

#[test]
fn a_type_inside_a_merged_one_is_counted_once() {
    // `Mark` stands in both types of one name. One of them goes, and with it a use of `Mark`, so
    // that it is used once and is no definition.
    #[derive(Typed)]
    #[allow(dead_code)]
    struct Mark {
        id: u8,
    }
    #[derive(Typed)]
    #[hyperfly(name = "Note")]
    #[allow(dead_code)]
    struct Note {
        mark: Mark,
    }
    #[derive(Typed)]
    #[hyperfly(name = "Note")]
    #[allow(dead_code)]
    struct SameNote {
        mark: Mark,
    }
    #[derive(Typed)]
    #[allow(dead_code)]
    struct Notes {
        one: Note,
        other: SameNote,
    }
    #[derive(Typed)]
    #[allow(dead_code)]
    struct Twice {
        one: Note,
        other: Note,
    }
    assert_eq!(definitions::<Notes>(), ["Note"]);
    assert_eq!(TypedCodec::<Notes>::schema(), TypedCodec::<Twice>::schema());
}

/// A function of the user's own may be called like something the derive has to say about a type.
#[test]
fn everyday_names_stay_free() {
    trait Draw {
        fn shape() -> &'static str;
    }
    #[derive(Encode)]
    struct Dot {
        x: u8,
    }
    impl Draw for Dot {
        fn shape() -> &'static str {
            "round"
        }
    }
    assert_eq!((Dot::shape(), Dot { x: 1 }.x), ("round", 1));
}
