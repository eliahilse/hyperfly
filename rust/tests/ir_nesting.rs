use hyperfly_core::{Codec, CompileOptions, ErrorCode, Field, Limits, Node, Plan, Value};

fn array(element: Node) -> Node {
    Node::Array {
        element: Box::new(element),
        length: None,
    }
}

fn nullable(inner: Node) -> Node {
    Node::Nullable(Box::new(inner))
}

fn single(ty: Node) -> Node {
    Node::Struct(vec![Field {
        name: "f".into(),
        ty,
        optional: false,
        nullable: false,
    }])
}

fn arrays(levels: usize, leaf: Node) -> Node {
    (0..levels).fold(leaf, |node, _| array(node))
}

fn nullables(levels: usize) -> Node {
    (0..levels).fold(Node::Bool, |node, level| {
        if level % 2 == 0 {
            nullable(node)
        } else {
            array(node)
        }
    })
}

fn structs(levels: usize, leaf: Node) -> Node {
    (0..levels).fold(leaf, |node, _| single(node))
}

fn compile(ir: Node) -> Result<Codec, hyperfly_core::Error> {
    Codec::compile(ir, CompileOptions::new())
}

fn assert_rejected(ir: Node) {
    let err = compile(ir).unwrap_err();
    assert_eq!(err.code(), ErrorCode::Ir);
    assert_eq!(err.message(), "$: artifact nests deeper than 512");
    assert_eq!(err.to_string(), "ir: $: artifact nests deeper than 512");
}

fn artifact_nesting(artifact: &str) -> usize {
    let (mut depth, mut deepest, mut in_string, mut escaped) = (0usize, 0usize, false, false);
    for ch in artifact.chars() {
        if in_string {
            match (escaped, ch) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => in_string = false,
                _ => {}
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' | '[' => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            '}' | ']' => depth -= 1,
            _ => {}
        }
    }
    deepest
}

fn assert_accepted(ir: Node) -> Codec {
    let codec = compile(ir).unwrap();
    assert_eq!(artifact_nesting(codec.artifact()), 512);
    codec
}

#[test]
fn nested_arrays_reach_the_bound() {
    assert_accepted(arrays(510, Node::Bool));
    assert_rejected(arrays(511, Node::Bool));
}

#[test]
fn enum_members_count_one_level() {
    let members = Node::Enum(vec!["a".into()]);
    assert_accepted(arrays(509, members.clone()));
    assert_rejected(arrays(510, members));
}

#[test]
fn nested_nullables_reach_the_bound() {
    assert_accepted(nullables(510));
    assert_rejected(nullables(511));
}

#[test]
fn each_struct_level_costs_three() {
    assert_accepted(structs(170, Node::Bool));
    assert_rejected(structs(170, nullable(Node::Bool)));
    assert_rejected(structs(171, Node::Bool));
}

#[test]
fn empty_struct_fields_array_counts() {
    assert_accepted(structs(169, arrays(2, Node::Struct(vec![]))));
    assert_rejected(structs(170, Node::Struct(vec![])));
}

#[test]
fn deepest_branch_decides() {
    let wide = Node::Struct(vec![
        Field {
            name: "shallow".into(),
            ty: Node::Bool,
            optional: false,
            nullable: false,
        },
        Field {
            name: "deep".into(),
            ty: arrays(507, Node::Bool),
            optional: true,
            nullable: true,
        },
    ]);
    assert_accepted(wide.clone());
    let Node::Struct(mut fields) = wide else {
        unreachable!()
    };
    fields[1].ty = arrays(508, Node::Bool);
    assert_rejected(Node::Struct(fields));
}

#[test]
fn mixed_shapes_compile_at_the_bound_for_both_plans() {
    let mixed = || array(structs(100, nullables(208)));
    assert_eq!(artifact_nesting(compile(mixed()).unwrap().artifact()), 511);
    let at_bound = || array(structs(100, nullables(209)));
    for plan in [Plan::Row, Plan::Columnar] {
        let codec = Codec::compile(at_bound(), CompileOptions::new().with_plan(plan)).unwrap();
        assert_eq!(artifact_nesting(codec.artifact()), 512);
        let err = Codec::compile(
            array(structs(100, nullables(210))),
            CompileOptions::new().with_plan(plan),
        )
        .unwrap_err();
        assert_eq!(err.code(), ErrorCode::Ir);
    }
}

#[test]
fn million_deep_ir_is_rejected_without_overflow() {
    assert_rejected(arrays(1_000_000, Node::Bool));
    assert_rejected(nullables(1_000_000));
    assert_rejected(structs(1_000_000, Node::Bool));
}

fn deep_value(levels: usize) -> Value {
    (0..levels).fold(Value::Bool(true), |value, _| Value::Array(vec![value]))
}

#[test]
fn raised_max_depth_round_trips_on_a_larger_stack() {
    on_stack(16 << 20, || {
        let mut limits = Limits::default();
        limits.max_depth = 1000;
        for plan in [Plan::Row, Plan::Columnar] {
            let options = CompileOptions::new()
                .with_plan(plan)
                .with_limits(limits.clone());
            let codec = Codec::compile(arrays(510, Node::Bool), options).unwrap();
            let value = deep_value(510);
            let bytes = codec.encode(&value).unwrap();
            assert_eq!(codec.decode(&bytes).unwrap(), value);
        }
    });
}

fn on_stack<T: Send + 'static>(size: usize, run: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(size)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap()
}

fn optional_structs(levels: usize) -> Node {
    (0..levels).fold(Node::Bool, |ty, _| {
        Node::Struct(vec![Field {
            name: "f".into(),
            ty,
            optional: true,
            nullable: false,
        }])
    })
}

fn nested_arrays(levels: usize) -> Value {
    (0..levels).fold(Value::Array(vec![]), |value, _| Value::Array(vec![value]))
}

fn nested_objects(levels: usize) -> Value {
    (0..levels).fold(Value::Object(vec![]), |value, _| {
        Value::Object(vec![("f".into(), value)])
    })
}

struct AtBound {
    name: &'static str,
    schema: fn() -> Node,
    value_of: fn(usize) -> Value,
    fits: usize,
}

const AT_BOUND: [AtBound; 3] = [
    AtBound {
        name: "arrays",
        schema: || arrays(510, Node::Bool),
        value_of: nested_arrays,
        fits: 60,
    },
    AtBound {
        name: "nullables",
        schema: || nullables(510),
        value_of: nested_arrays,
        fits: 30,
    },
    AtBound {
        name: "structs",
        schema: || optional_structs(170),
        value_of: nested_objects,
        fits: 60,
    },
];

#[test]
fn at_bound_schemas_fit_a_2_mib_stack_at_default_limits() {
    for AtBound {
        name,
        schema,
        value_of,
        fits,
    } in AT_BOUND
    {
        for plan in [Plan::Row, Plan::Columnar] {
            let mut limits = Limits::default();
            limits.max_depth = 1000;
            let past = on_stack(64 << 20, move || {
                let options = CompileOptions::new().with_plan(plan).with_limits(limits);
                Codec::compile(schema(), options)
                    .unwrap()
                    .encode(&value_of(100))
                    .unwrap()
            });
            on_stack(2 << 20, move || {
                let codec =
                    Codec::compile(schema(), CompileOptions::new().with_plan(plan)).unwrap();
                assert_eq!(artifact_nesting(codec.artifact()), 512, "{name}");
                let copy = codec.clone();
                drop(codec);
                let value = value_of(fits);
                let bytes = copy.encode(&value).unwrap();
                assert_eq!(copy.decode(&bytes).unwrap(), value, "{name}");
                let err = copy.encode(&value_of(100)).unwrap_err();
                assert_eq!(err.code(), ErrorCode::Depth, "{name}");
                let err = copy.decode(&past).unwrap_err();
                assert_eq!(err.code(), ErrorCode::Depth, "{name}");
            });
        }
    }
}

#[test]
fn pooled_nesting_and_unvalidated_serialization_are_stack_bounded() {
    on_stack(2 << 20, || {
        let ir = (0..100_000).fold(Node::Json, |ty, _| Node::Map(Box::new(ty)));
        let mut text = String::new();
        hyperfly_core::serialize_node(&ir, &mut text);
        assert_eq!(text.matches("\"map\"").count(), 100_000);
        let options = CompileOptions::new().with_plan(Plan::Pooled);
        let error = Codec::compile(ir, options).unwrap_err();
        assert_eq!(error.message(), "$: artifact nests deeper than 512");
    });
}

#[test]
fn pooled_graph_checks_follow_references_without_recursion() {
    use hyperfly_core::Named;
    on_stack(2 << 20, || {
        let options = CompileOptions::new().with_plan(Plan::Pooled);
        for leaf in [Node::Bool, Node::Struct(Vec::new()), Node::Ref("0".into())] {
            let valid = matches!(leaf, Node::Bool);
            let mut defs: Vec<_> = (0..10_000)
                .map(|i| Named {
                    name: i.to_string(),
                    ty: single(Node::Ref((i + 1).to_string())),
                })
                .collect();
            defs.push(Named {
                name: "10000".into(),
                ty: single(leaf),
            });
            let ir = Node::Defs {
                defs,
                root: Box::new(array(Node::Ref("0".into()))),
            };
            let result = Codec::compile(ir, options.clone());
            if valid {
                result.unwrap();
            } else {
                assert_eq!(result.unwrap_err().code(), ErrorCode::Ir);
            }
        }
    });
}

#[test]
fn pooled_kinds_are_plan_specific_and_exclude_profiles() {
    use hyperfly_core::{Named, Profile, ProfileColumn};
    for kind in [
        Node::Json,
        Node::Map(Box::new(Node::Str)),
        Node::Union {
            tag: "kind".into(),
            variants: vec![Named {
                name: "x".into(),
                ty: Node::Struct(vec![]),
            }],
        },
        Node::OneOf(vec![Node::Bool, Node::Str]),
        Node::Defs {
            defs: vec![Named {
                name: "x".into(),
                ty: Node::Str,
            }],
            root: Box::new(Node::Ref("x".into())),
        },
        Node::Ref("x".into()),
    ] {
        for plan in [Plan::Row, Plan::Columnar] {
            let error = Codec::compile(single(kind.clone()), CompileOptions::new().with_plan(plan))
                .unwrap_err();
            assert_eq!(error.code(), ErrorCode::Ir);
        }
    }
    let profile = Profile::new(1, vec![ProfileColumn::new(0).with_dict(vec!["x".into()])]);
    let options = CompileOptions::new()
        .with_plan(Plan::Pooled)
        .with_profile(profile);
    assert_eq!(
        Codec::compile(array(single(Node::Str)), options)
            .unwrap_err()
            .code(),
        ErrorCode::Ir
    );
}

#[test]
fn pooled_at_512_fits_a_2_mib_stack() {
    use hyperfly_core::Named;
    on_stack(2 << 20, || {
        let options = CompileOptions::new().with_plan(Plan::Pooled);
        let maps = |n| (0..n).fold(Node::Json, |ty, _| Node::Map(Box::new(ty)));
        let choices = |n| (0..n).fold(Node::Bool, |ty, _| Node::OneOf(vec![Node::Bool, array(ty)]));
        let unions = |n| {
            (0..n).fold(Node::Str, |ty, _| Node::Union {
                tag: "k".into(),
                variants: vec![Named {
                    name: "x".into(),
                    ty: single(ty),
                }],
            })
        };
        let named = |n| Node::Defs {
            defs: vec![Named {
                name: "d".into(),
                ty: maps(n),
            }],
            root: Box::new(Node::Ref("d".into())),
        };
        for ir in [maps(510), choices(170), unions(85), named(507)] {
            let codec = Codec::compile(ir, options.clone()).unwrap();
            assert_eq!(artifact_nesting(codec.artifact()), 512);
            let copy = codec.clone();
            drop(codec);
            assert_eq!(copy.plan(), Plan::Pooled);
        }
        for ir in [maps(511), choices(171), unions(86), named(508)] {
            let err = Codec::compile(ir, options.clone()).unwrap_err();
            assert_eq!(err.message(), "$: artifact nests deeper than 512");
        }
        for ir in [maps(510), Node::Json] {
            let codec = Codec::compile(ir, options.clone()).unwrap();
            let value = nested_objects(64);
            assert_eq!(codec.decode(&codec.encode(&value).unwrap()).unwrap(), value);
            let past = nested_objects(65);
            assert_eq!(codec.encode(&past).unwrap_err().code(), ErrorCode::Depth);
            let mut limits = Limits::default();
            limits.max_depth = 65;
            let loose =
                Codec::compile(codec.ir().clone(), options.clone().with_limits(limits)).unwrap();
            let bytes = loose.encode(&past).unwrap();
            assert_eq!(codec.decode(&bytes).unwrap_err().code(), ErrorCode::Depth);
        }
    });
}

#[test]
fn pooled_transparent_nodes_do_not_consume_depth_or_stack_levels() {
    use hyperfly_core::Named;
    on_stack(2 << 20, || {
        let ir = Node::Defs {
            defs: vec![
                Named {
                    name: "choice".into(),
                    ty: Node::OneOf(vec![Node::Bool, Node::Ref("tagged".into())]),
                },
                Named {
                    name: "tagged".into(),
                    ty: Node::Union {
                        tag: "k".into(),
                        variants: vec![Named {
                            name: "x".into(),
                            ty: Node::Ref("body".into()),
                        }],
                    },
                },
                Named {
                    name: "body".into(),
                    ty: single(Node::Ref("choice".into())),
                },
            ],
            root: Box::new(Node::Ref("choice".into())),
        };
        let codec = Codec::compile(ir, CompileOptions::new().with_plan(Plan::Pooled)).unwrap();
        let chain = |n| {
            (0..n).fold(Value::Bool(true), |v, _| {
                Value::Object(vec![("k".into(), Value::Str("x".into())), ("f".into(), v)])
            })
        };
        let value = chain(64);
        assert_eq!(codec.decode(&codec.encode(&value).unwrap()).unwrap(), value);
        assert_eq!(
            codec.encode(&chain(65)).unwrap_err().code(),
            ErrorCode::Depth
        );
        let mut bytes = [1, 0].repeat(65);
        bytes.extend_from_slice(&[0; 4]);
        assert_eq!(
            codec.decode_body(&bytes).unwrap_err().code(),
            ErrorCode::Depth
        );
    });
}
