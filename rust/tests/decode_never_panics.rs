use std::sync::OnceLock;

use hyperfly_core::{
    Codec, CompileOptions, Derivation, Field, GrammarCase, GrammarNum, GrammarToken, Limits,
    Literal, Node, Plan, Profile, ProfileColumn, Value, HEADER_SIZE,
};
use proptest::prelude::*;
use proptest::test_runner::Config;

struct Case {
    codec: Codec,
    header: Vec<u8>,
    seeds: Vec<Vec<u8>>,
}

fn field(name: &str, ty: Node) -> Field {
    Field {
        name: name.into(),
        ty,
        optional: false,
        nullable: false,
    }
}

fn optional(mut f: Field) -> Field {
    f.optional = true;
    f
}

fn nullable(mut f: Field) -> Field {
    f.nullable = true;
    f
}

fn int() -> Node {
    Node::Int {
        min: None,
        max: None,
    }
}

fn array(element: Node) -> Node {
    Node::Array {
        element: Box::new(element),
        length: None,
    }
}

fn obj(entries: Vec<(&str, Value)>) -> Value {
    Value::Object(entries.into_iter().map(|(k, v)| (k.into(), v)).collect())
}

fn s(v: &str) -> Value {
    Value::Str(v.into())
}

fn row_ir() -> Node {
    Node::Struct(vec![
        field("i", int()),
        field(
            "m",
            Node::Int {
                min: Some(0),
                max: Some(1000),
            },
        ),
        field("f", Node::Float64),
        field("b", Node::Bool),
        field("s", Node::Str),
        field("y", Node::Bytes),
        field("e", Node::Enum(vec!["a".into(), "b".into(), "c".into()])),
        field("l", Node::Literal(Literal::Str("x".into()))),
        field("n", Node::Nullable(Box::new(int()))),
        optional(field("o", Node::Str)),
        field("arr", array(Node::Nullable(Box::new(Node::Str)))),
        field(
            "fixed",
            Node::Array {
                element: Box::new(int()),
                length: Some(3),
            },
        ),
        field("nested", array(array(Node::Bool))),
    ])
}

fn row_value(i: i64) -> Value {
    obj(vec![
        ("i", Value::Int(-i * 1000)),
        ("m", Value::Int(i % 1000)),
        ("f", Value::Float(i as f64 * 0.25)),
        ("b", Value::Bool(i % 2 == 0)),
        ("s", s("hello")),
        ("y", Value::Bytes(vec![0, 1, 2, 255])),
        ("e", s("b")),
        ("l", s("x")),
        (
            "n",
            if i % 2 == 0 {
                Value::Null
            } else {
                Value::Int(i)
            },
        ),
        ("o", s("present")),
        ("arr", Value::Array(vec![s("a"), Value::Null, s("bc")])),
        (
            "fixed",
            Value::Array(vec![Value::Int(1), Value::Int(2), Value::Int(i)]),
        ),
        (
            "nested",
            Value::Array(vec![
                Value::Array(vec![Value::Bool(true), Value::Bool(false)]),
                Value::Array(vec![]),
            ]),
        ),
    ])
}

fn columnar_ir(eligible: bool) -> Node {
    let mut fields = vec![
        field("id", int()),
        nullable(field("price", Node::Float64)),
        optional(field("flag", Node::Bool)),
        field("name", Node::Str),
        optional(nullable(field("note", Node::Str))),
        field("kind", Node::Enum(vec!["buy".into(), "sell".into()])),
        field(
            "meta",
            Node::Struct(vec![
                field("region", Node::Str),
                field(
                    "weight",
                    Node::Int {
                        min: Some(0),
                        max: None,
                    },
                ),
            ]),
        ),
        optional(field("blob", Node::Bytes)),
        field("lit", Node::Literal(Literal::Int(7))),
        field("delta", int()),
        nullable(field("reading", Node::Float64)),
    ];
    if !eligible {
        fields.push(field("tags", array(Node::Str)));
    }
    array(Node::Struct(fields))
}

fn columnar_value(rows: i64, eligible: bool) -> Value {
    Value::Array(
        (0..rows)
            .map(|i| {
                let mut entries = vec![
                    ("id", Value::Int(1000 + i * 3)),
                    (
                        "price",
                        if i % 3 == 0 {
                            Value::Null
                        } else {
                            Value::Float(i as f64 * 1.5)
                        },
                    ),
                ];
                if i % 2 == 0 {
                    entries.push(("flag", Value::Bool(i % 4 == 0)));
                }
                entries.push(("name", s(&format!("user-{}", i % 4))));
                if i % 3 == 1 {
                    entries.push(("note", Value::Null));
                } else if i % 3 == 2 {
                    entries.push(("note", s("a note that repeats a note that repeats")));
                }
                entries.push(("kind", s(if i % 2 == 0 { "buy" } else { "sell" })));
                entries.push((
                    "meta",
                    obj(vec![("region", s("eu")), ("weight", Value::Int(i * 7))]),
                ));
                if i % 4 != 3 {
                    entries.push(("blob", Value::Bytes(vec![i as u8; (i % 5) as usize])));
                }
                entries.push(("lit", Value::Int(7)));
                entries.push((
                    "delta",
                    Value::Int(if i % 9 == 4 { 1 << 40 } else { i % 6 }),
                ));
                entries.push((
                    "reading",
                    if i % 5 == 0 {
                        Value::Null
                    } else {
                        Value::Float((i as f64).sin() * 1e3)
                    },
                ));
                if !eligible {
                    entries.push(("tags", Value::Array(vec![s("t"); (i % 3) as usize])));
                }
                obj(entries)
            })
            .collect(),
    )
}

fn profiled_ir() -> Node {
    array(Node::Struct(vec![
        field("actor", Node::Str),
        field("email", Node::Str),
        field("order", Node::Str),
        field("plain", Node::Str),
    ]))
}

fn profile() -> Profile {
    Profile::new(
        2,
        vec![
            ProfileColumn::new(0).with_dict(vec!["alice".into(), "bob".into()]),
            ProfileColumn::new(1).with_derived(Derivation {
                source: 0,
                values: vec!["alice@example.com".into(), "bob@example.com".into()],
            }),
            ProfileColumn::new(2).with_grammar(vec![
                GrammarToken::Lit("ord_".into()),
                GrammarToken::Num(GrammarNum {
                    base: 16,
                    len: 4,
                    case: GrammarCase::Lower,
                }),
            ]),
        ],
    )
}

fn profiled_value(rows: usize) -> Value {
    Value::Array(
        (0..rows)
            .map(|i| {
                let (actor, email) = match i % 3 {
                    0 => ("alice", "alice@example.com"),
                    1 => ("bob", "bob@example.com"),
                    _ => ("carol", "carol@example.com"),
                };
                obj(vec![
                    ("actor", s(actor)),
                    ("email", s(email)),
                    (
                        "order",
                        s(&if i == 2 {
                            "free-form".to_string()
                        } else {
                            format!("ord_{:04x}", i * 37)
                        }),
                    ),
                    ("plain", s("text")),
                ])
            })
            .collect(),
    )
}

fn case(codec: Codec, values: Vec<Value>) -> Case {
    let header = codec.encode(&values[0]).unwrap()[..HEADER_SIZE].to_vec();
    let seeds = values
        .iter()
        .map(|v| codec.encode_body(v).unwrap())
        .collect();
    Case {
        codec,
        header,
        seeds,
    }
}

fn cases() -> &'static [Case] {
    static CASES: OnceLock<Vec<Case>> = OnceLock::new();
    CASES.get_or_init(|| {
        let mut tight = Limits::default();
        tight.max_depth = 3;
        tight.max_items = 4;
        tight.max_byte_length = 4;
        tight.max_amplification = 2;
        vec![
            case(
                Codec::compile(row_ir(), CompileOptions::new()).unwrap(),
                vec![row_value(1), row_value(2)],
            ),
            case(
                Codec::compile(
                    array(Node::Nullable(Box::new(array(int())))),
                    CompileOptions::new().with_limits(tight),
                )
                .unwrap(),
                vec![Value::Array(vec![
                    Value::Null,
                    Value::Array(vec![Value::Int(1), Value::Int(-2)]),
                ])],
            ),
            case(
                Codec::compile(
                    columnar_ir(true),
                    CompileOptions::new().with_plan(Plan::Columnar),
                )
                .unwrap(),
                vec![
                    columnar_value(1, true),
                    columnar_value(9, true),
                    columnar_value(40, true),
                ],
            ),
            case(
                Codec::compile(
                    columnar_ir(true),
                    CompileOptions::new()
                        .with_plan(Plan::Columnar)
                        .with_pack(false),
                )
                .unwrap(),
                vec![columnar_value(12, true)],
            ),
            case(
                Codec::compile(
                    columnar_ir(false),
                    CompileOptions::new().with_plan(Plan::Columnar),
                )
                .unwrap(),
                vec![columnar_value(9, false)],
            ),
            case(
                Codec::compile(
                    profiled_ir(),
                    CompileOptions::new()
                        .with_plan(Plan::Columnar)
                        .with_profile(profile()),
                )
                .unwrap(),
                vec![profiled_value(1), profiled_value(8)],
            ),
        ]
    })
}

fn config() -> Config {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|cases| cases.parse().ok())
        .unwrap_or(2048);
    Config {
        cases,
        failure_persistence: None,
        ..Config::default()
    }
}

#[derive(Debug, Clone)]
enum Mutation {
    Set(usize, u8),
    Insert(usize, u8),
    Remove(usize),
    Truncate(usize),
}

fn mutation() -> impl Strategy<Value = Mutation> {
    prop_oneof![
        4 => (any::<usize>(), any::<u8>()).prop_map(|(i, b)| Mutation::Set(i, b)),
        1 => (any::<usize>(), any::<u8>()).prop_map(|(i, b)| Mutation::Insert(i, b)),
        1 => any::<usize>().prop_map(Mutation::Remove),
        1 => any::<usize>().prop_map(Mutation::Truncate),
    ]
}

fn apply(body: &mut Vec<u8>, m: &Mutation) {
    let len = body.len();
    match *m {
        Mutation::Set(i, b) if len > 0 => body[i % len] = b,
        Mutation::Insert(i, b) => body.insert(i % (len + 1), b),
        Mutation::Remove(i) if len > 0 => {
            body.remove(i % len);
        }
        Mutation::Truncate(i) => body.truncate(i % (len + 1)),
        _ => {}
    }
}

fn exercise(c: &Case, body: &[u8]) {
    if let Ok(value) = c.codec.decode_body(body) {
        let _ = c.codec.encode_body(&value);
    }
    let mut wire = c.header.clone();
    wire.extend_from_slice(body);
    let _ = c.codec.decode(&wire);
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn arbitrary_bytes_never_panic(index in any::<usize>(), body in proptest::collection::vec(any::<u8>(), 0..256)) {
        let all = cases();
        exercise(&all[index % all.len()], &body);
    }

    #[test]
    fn mutated_bodies_never_panic(
        index in any::<usize>(),
        seed in any::<usize>(),
        mutations in proptest::collection::vec(mutation(), 1..8),
    ) {
        let all = cases();
        let c = &all[index % all.len()];
        let mut body = c.seeds[seed % c.seeds.len()].clone();
        for m in &mutations {
            apply(&mut body, m);
        }
        exercise(c, &body);
    }
}

#[test]
fn seeds_round_trip() {
    for c in cases() {
        for seed in &c.seeds {
            let value = c.codec.decode_body(seed).unwrap();
            assert_eq!(&c.codec.encode_body(&value).unwrap(), seed);
        }
    }
}

#[test]
fn columnar_case_uses_the_columnar_layout() {
    let value = columnar_value(9, true);
    let body = |plan| {
        Codec::compile(columnar_ir(true), CompileOptions::new().with_plan(plan))
            .unwrap()
            .encode_body(&value)
            .unwrap()
    };
    assert_ne!(body(Plan::Columnar), body(Plan::Row));
}

fn pooled_codec() -> &'static Codec {
    use hyperfly_core::Named;
    static CODEC: OnceLock<Codec> = OnceLock::new();
    CODEC.get_or_init(|| {
        let ir = Node::Defs {
            defs: vec![Named {
                name: "block".into(),
                ty: Node::OneOf(vec![
                    Node::Str,
                    Node::Union {
                        tag: "kind".into(),
                        variants: vec![
                            Named {
                                name: "group".into(),
                                ty: Node::Struct(vec![
                                    field("items", array(Node::Ref("block".into()))),
                                    field("attrs", Node::Map(Box::new(Node::Json))),
                                ]),
                            },
                            Named {
                                name: "break".into(),
                                ty: Node::Struct(vec![]),
                            },
                        ],
                    },
                ]),
            }],
            root: Box::new(Node::Ref("block".into())),
        };
        Codec::compile(ir, CompileOptions::new().with_plan(Plan::Pooled)).unwrap()
    })
}

fn text() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("".into()),
        Just("🚀雪".into()),
        Just("__proto__".into()),
        ".{0,10}"
    ]
}

fn json_value() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        (hyperfly_core::INT_MIN..=hyperfly_core::INT_MAX).prop_map(Value::Int),
        any::<i32>().prop_map(|n| Value::Float(n as f64 + 0.5)),
        text().prop_map(Value::Str),
    ]
    .prop_recursive(3, 16, 3, |child| {
        prop_oneof![
            proptest::collection::vec(child.clone(), 0..4).prop_map(Value::Array),
            proptest::collection::btree_map(text(), child, 0..4)
                .prop_map(|map| Value::Object(map.into_iter().collect())),
        ]
    })
}

fn block() -> impl Strategy<Value = Value> {
    prop_oneof![
        text().prop_map(Value::Str),
        Just(obj(vec![("kind", s("break"))])),
    ]
    .prop_recursive(3, 12, 3, |child| {
        (
            proptest::collection::vec(child, 0..4),
            proptest::collection::btree_map(text(), json_value(), 0..3),
        )
            .prop_map(|(items, attrs)| {
                obj(vec![
                    ("kind", s("group")),
                    ("items", Value::Array(items)),
                    ("attrs", Value::Object(attrs.into_iter().collect())),
                ])
            })
    })
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn pooled_recursive_values_round_trip_and_survive_damage(
        value in block(),
        mutations in proptest::collection::vec(mutation(), 1..8),
    ) {
        let codec = pooled_codec();
        let mut wire = codec.encode(&value).unwrap();
        prop_assert_eq!(codec.decode(&wire).unwrap(), value);
        let mut body = wire.split_off(HEADER_SIZE);
        for m in &mutations {
            apply(&mut body, m);
        }
        wire.extend_from_slice(&body);
        match (codec.decode(&wire), codec.decode_body(&body)) {
            (Ok(a), Ok(b)) => prop_assert_eq!(a,b),
            (Err(a), Err(b)) => prop_assert_eq!(a.code(),b.code()),
            _ => prop_assert!(false, "body and envelope disagree"),
        }
    }

    #[test]
    fn arbitrary_pooled_bodies_never_panic(
        mut data in proptest::collection::vec(any::<u8>(), 0..256),
        block in ".{0,32}",
    ) {
        let json = Codec::compile(Node::Json, CompileOptions::new().with_plan(Plan::Pooled)).unwrap();
        for codec in [pooled_codec(), &json] {
            let _ = codec.decode_body(&data);
        }
        // A valid footer and text block exercise paths after the initial UTF-8 check.
        data.extend_from_slice(block.as_bytes());
        data.extend_from_slice(&(block.len() as u32).to_le_bytes());
        for codec in [pooled_codec(), &json] {
            let _ = codec.decode_body(&data);
        }
    }
}
