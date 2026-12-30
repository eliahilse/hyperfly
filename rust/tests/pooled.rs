use hyperfly_core::{
    Codec, CompileOptions, ErrorCode, Field, Limits, Node, Plan, Value, INT_MAX, INT_MIN,
};

fn pooled(ir: Node) -> Codec {
    Codec::compile(ir, CompileOptions::new().with_plan(Plan::Pooled)).unwrap()
}

#[test]
fn json_numbers_have_exact_tags_and_rust_types() {
    let codec = pooled(Node::Json);
    for f in [0.0, -0.0, 3.0, INT_MIN as f64, INT_MAX as f64] {
        let wire = codec.encode_body(&Value::Float(f)).unwrap();
        assert_eq!(wire[0], 3);
        assert_eq!(codec.decode_body(&wire).unwrap(), Value::Int(f as i64));
        assert_eq!(wire, codec.encode_body(&Value::Int(f as i64)).unwrap());
    }
    for f in [
        0.1,
        f64::MIN_POSITIVE,
        (INT_MAX + 1) as f64,
        (INT_MIN - 1) as f64,
        (1i64 << 60) as f64,
        f64::MAX,
    ] {
        let wire = codec.encode_body(&Value::Float(f)).unwrap();
        assert_eq!(wire[0], 4);
        assert_eq!(codec.decode_body(&wire).unwrap(), Value::Float(f));
    }
    for n in [INT_MAX + 1, INT_MIN - 1, 1 << 60, i64::MIN, i64::MAX] {
        assert_eq!(
            codec.encode_body(&Value::Int(n)).unwrap_err().code(),
            ErrorCode::Type
        );
    }
    for f in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
        assert_eq!(
            codec.encode_body(&Value::Float(f)).unwrap_err().code(),
            ErrorCode::Float
        );
    }
}

#[test]
fn duplicate_keys_follow_the_charge_and_precede_the_value() {
    let value = Value::Object(vec![
        ("a".into(), Value::Bool(true)),
        ("a".into(), Value::Bytes(vec![])),
    ]);
    for ir in [Node::Map(Box::new(Node::Bool)), Node::Json] {
        let codec = pooled(ir.clone());
        assert_eq!(
            codec.encode(&value).unwrap_err().code(),
            ErrorCode::Duplicate
        );
        let mut limits = Limits::default();
        limits.max_total_bytes = 1;
        let tight = Codec::compile(
            ir,
            CompileOptions::new()
                .with_plan(Plan::Pooled)
                .with_limits(limits),
        )
        .unwrap();
        assert_eq!(tight.encode(&value).unwrap_err().code(), ErrorCode::Limit);
    }
}

#[test]
fn equal_introductions_get_distinct_indexes_and_reencode_as_repeats() {
    let codec = pooled(Node::Array {
        element: Box::new(Node::Str),
        length: None,
    });
    let wire = [4, 2, 2, 3, 1, b'a', b'a', 2, 0, 0, 0];
    let value = codec.decode_body(&wire).unwrap();
    assert_eq!(value, Value::Array(vec![Value::Str("a".into()); 4]));
    assert_eq!(
        codec.encode_body(&value).unwrap(),
        [4, 2, 1, 1, 1, b'a', 1, 0, 0, 0]
    );
}

#[test]
fn structure_preflight_and_bitmap_errors_keep_declared_order() {
    let codec = pooled(Node::Struct(vec![
        Field {
            name: "a".into(),
            ty: Node::Bool,
            optional: false,
            nullable: false,
        },
        Field {
            name: "b".into(),
            ty: Node::Str,
            optional: false,
            nullable: false,
        },
        Field {
            name: "c".into(),
            ty: Node::Str,
            optional: true,
            nullable: true,
        },
    ]));
    let value = Value::Object(vec![("a".into(), Value::Int(1))]);
    assert_eq!(
        codec.encode(&value).unwrap_err().code(),
        ErrorCode::Required
    );
    for (body, expected) in [
        ([0, 1, 2, 0, 0, 0, 0, 0], ErrorCode::Marker),
        ([0, 2, 2, 0, 0, 0, 0, 0], ErrorCode::Bitmap),
        ([0, 1, 0, 0, 0, 0, 0, 0], ErrorCode::Bitmap),
    ] {
        assert_eq!(codec.decode_body(&body).unwrap_err().code(), expected);
    }
}

#[test]
fn counts_and_references_compare_all_wire_bits() {
    let mut limits = Limits::default();
    limits.max_items = u64::MAX;
    limits.max_total_items = u64::MAX;
    limits.max_byte_length = u64::MAX;
    limits.max_total_bytes = u64::MAX;
    limits.max_byte_amplification = u64::MAX;
    let opts = CompileOptions::new()
        .with_plan(Plan::Pooled)
        .with_limits(limits);
    for (ir, mut body, code) in [
        (Node::Bytes, vec![], ErrorCode::Truncated),
        (Node::Map(Box::new(Node::Json)), vec![], ErrorCode::Limit),
        (
            Node::Array {
                element: Box::new(Node::Str),
                length: None,
            },
            vec![2, 0],
            ErrorCode::Range,
        ),
    ] {
        // 2^33, or repeat of 2^32 after one introduction.
        body.extend_from_slice(&[
            if body.is_empty() { 0x80 } else { 0x81 },
            0x80,
            0x80,
            0x80,
            0x20,
            0,
            0,
            0,
            0,
        ]);
        let codec = Codec::compile(ir, opts.clone()).unwrap();
        assert_eq!(codec.decode_body(&body).unwrap_err().code(), code);
    }
}

#[test]
fn errors_name_the_place_in_the_value() {
    let row = Node::Struct(vec![Field {
        name: "n".into(),
        ty: Node::Int {
            min: Some(0),
            max: Some(9),
        },
        optional: false,
        nullable: false,
    }]);
    let codec = pooled(Node::Map(Box::new(Node::Array {
        element: Box::new(row),
        length: None,
    })));
    let value = |n: Value| {
        let row = |n| Value::Object(vec![("n".into(), n)]);
        Value::Object(vec![(
            "a b".into(),
            Value::Array(vec![row(Value::Int(1)), row(n)]),
        )])
    };
    let encode = codec
        .encode_body(&value(Value::Str("x".into())))
        .unwrap_err();
    assert_eq!(encode.code(), ErrorCode::Type);
    assert!(
        encode.message().starts_with(r#"$["a b"][1].n: "#),
        "{encode}"
    );
    let mut body = codec.encode_body(&value(Value::Int(9))).unwrap();
    let last = body.iter().rposition(|b| *b == 9).unwrap();
    body[last] = 10;
    let decode = codec.decode_body(&body).unwrap_err();
    assert_eq!(decode.code(), ErrorCode::Range);
    assert!(
        decode.message().starts_with(r#"$["a b"][1].n: "#),
        "{decode}"
    );
    let root = pooled(Node::Bool).encode_body(&Value::Null).unwrap_err();
    assert!(root.message().starts_with("$: "), "{root}");
}
