use hyperfly_core::{
    fingerprint_of, serialize_artifact, Codec, CompileOptions, Derivation, ErrorCode, Field,
    GrammarCase, GrammarNum, GrammarToken, Limits, Literal, Named, Node, Plan, Profile,
    ProfileColumn, Value,
};
use serde_json::Value as Json;

fn required<'a>(json: &'a Json, key: &str) -> Result<&'a Json, String> {
    json.get(key).ok_or_else(|| format!("missing IR key {key}"))
}

fn string(json: &Json) -> Result<String, String> {
    json.as_str()
        .map(str::to_owned)
        .ok_or_else(|| "IR string required (lone surrogates are unrepresentable)".to_owned())
}

fn flag(field: &Json, name: &str) -> Result<bool, String> {
    field.get(name).map_or(Ok(false), |value| {
        value
            .as_bool()
            .ok_or_else(|| format!("{name} flag must be a boolean"))
    })
}

fn known(json: &Json, allowed: &[&str]) -> Result<(), String> {
    match json.as_object() {
        Some(object) => match object.keys().find(|key| !allowed.contains(&key.as_str())) {
            Some(key) => Err(format!("unknown IR key {key}")),
            None => Ok(()),
        },
        None => Err("IR objects required".to_owned()),
    }
}

fn list<'a>(json: &'a Json, key: &str) -> Result<&'a [Json], String> {
    required(json, key)?
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("{key} must be an array"))
}

fn named(json: &Json, key: &str) -> Result<Vec<Named>, String> {
    list(json, key)?
        .iter()
        .map(|entry| {
            known(entry, &["name", "type"])?;
            Ok(Named {
                name: string(required(entry, "name")?)?,
                ty: node_of(required(entry, "type")?)?,
            })
        })
        .collect()
}

fn node_of(mut json: &Json) -> Result<Node, String> {
    enum Wrapper {
        Map,
        Array(Option<u64>),
        Nullable,
    }
    let mut wrappers = Vec::new();
    loop {
        match json["kind"].as_str() {
            Some("array") => {
                known(json, &["kind", "element", "length"])?;
                let length = json
                    .get("length")
                    .map(|v| {
                        natural(v)
                            .ok_or_else(|| "array length must be a non-negative integer".to_owned())
                    })
                    .transpose()?;
                wrappers.push(Wrapper::Array(length));
                json = required(json, "element")?;
            }
            Some("map") => {
                known(json, &["kind", "value"])?;
                wrappers.push(Wrapper::Map);
                json = required(json, "value")?;
            }
            Some("nullable") => {
                known(json, &["kind", "inner"])?;
                wrappers.push(Wrapper::Nullable);
                json = required(json, "inner")?;
            }
            _ => break,
        }
    }
    let mut ty = inner_node(json)?;
    for wrapper in wrappers.into_iter().rev() {
        ty = match wrapper {
            Wrapper::Map => Node::Map(Box::new(ty)),
            Wrapper::Array(length) => Node::Array {
                element: Box::new(ty),
                length,
            },
            Wrapper::Nullable => Node::Nullable(Box::new(ty)),
        };
    }
    Ok(ty)
}

fn inner_node(json: &Json) -> Result<Node, String> {
    let kind = required(json, "kind")?
        .as_str()
        .ok_or_else(|| "IR kind must be a string".to_owned())?;
    let allowed: &[&str] = match kind {
        "union" => &["kind", "tag", "variants"],
        "oneOf" => &["kind", "variants"],
        "ref" => &["kind", "name"],
        "defs" => &["kind", "defs", "root"],
        "int" => &["kind", "min", "max"],
        "literal" => &["kind", "value"],
        "enum" => &["kind", "members"],
        "struct" => &["kind", "fields"],
        _ => &["kind"],
    };
    known(json, allowed)?;
    Ok(match kind {
        "union" => Node::Union {
            tag: string(required(json, "tag")?)?,
            variants: named(json, "variants")?,
        },
        "oneOf" => Node::OneOf(
            list(json, "variants")?
                .iter()
                .map(node_of)
                .collect::<Result<_, _>>()?,
        ),
        "json" => Node::Json,
        "defs" => Node::Defs {
            defs: named(json, "defs")?,
            root: Box::new(node_of(required(json, "root")?)?),
        },
        "ref" => Node::Ref(string(required(json, "name")?)?),
        "bool" => Node::Bool,
        "float64" => Node::Float64,
        "string" => Node::Str,
        "bytes" => Node::Bytes,
        "int" => Node::Int {
            min: json.get("min").map(integer).transpose()?,
            max: json.get("max").map(integer).transpose()?,
        },
        "literal" => Node::Literal(match required(json, "value")? {
            Json::Null => Literal::Null,
            Json::Bool(b) => Literal::Bool(*b),
            Json::Number(_) => Literal::Int(integer(&json["value"])?),
            Json::String(s) => Literal::Str(s.clone()),
            _ => return Err("literal must be a string, boolean, null, or integer".to_owned()),
        }),
        "enum" => Node::Enum(
            required(json, "members")?
                .as_array()
                .ok_or_else(|| "enum members must be an array".to_owned())?
                .iter()
                .map(string)
                .collect::<Result<_, _>>()?,
        ),
        "struct" => Node::Struct(
            required(json, "fields")?
                .as_array()
                .ok_or_else(|| "struct fields must be an array".to_owned())?
                .iter()
                .map(|f| {
                    known(f, &["name", "type", "optional", "nullable"])?;
                    Ok(Field {
                        name: string(required(f, "name")?)?,
                        ty: node_of(required(f, "type")?)?,
                        optional: flag(f, "optional")?,
                        nullable: flag(f, "nullable")?,
                    })
                })
                .collect::<Result<_, String>>()?,
        ),
        other => return Err(format!("unknown IR kind {other}")),
    })
}

/// An integral JSON number within ±(2^53−1), whether it parsed as an integer or a float.
fn integral(json: &Json) -> Option<i64> {
    const SAFE: f64 = 9_007_199_254_740_991.0;
    json.as_i64().or_else(|| {
        json.as_f64()
            .filter(|f| f.fract() == 0.0 && f.abs() <= SAFE)
            .map(|f| f as i64)
    })
}

fn integer(json: &Json) -> Result<i64, String> {
    integral(json).ok_or_else(|| "IR integer required".to_owned())
}

fn natural(json: &Json) -> Option<u64> {
    integral(json).and_then(|value| u64::try_from(value).ok())
}

fn value_of(json: &Json) -> Value {
    match json {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Int(i)
            } else {
                Value::Float(n.as_f64().unwrap())
            }
        }
        Json::String(s) => Value::Str(s.clone()),
        Json::Array(items) => Value::Array(items.iter().map(value_of).collect()),
        Json::Object(entries) if entries.len() == 1 && entries.contains_key("$bytes") => {
            Value::Bytes(from_hex(entries["$bytes"].as_str().unwrap()))
        }
        Json::Object(entries) => Value::Object(
            entries
                .iter()
                .map(|(k, v)| (k.clone(), value_of(v)))
                .collect(),
        ),
    }
}

fn deep_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Int(x), Value::Float(y)) | (Value::Float(y), Value::Int(x)) => *x as f64 == *y,
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| deep_eq(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .zip(y)
                    .all(|((ka, va), (kb, vb))| ka == kb && deep_eq(va, vb))
        }
        _ => a == b,
    }
}

fn from_hex(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn load(name: &str) -> Json {
    let path = format!("{}/../spec/vectors/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(path).unwrap();
    let mut de = serde_json::Deserializer::from_str(&text);
    de.disable_recursion_limit();
    let json = serde::Deserialize::deserialize(serde_stacker::Deserializer::new(&mut de)).unwrap();
    de.end().unwrap();
    json
}

fn compile(ir: &Json, plan: Plan) -> Codec {
    Codec::compile(node_of(ir).unwrap(), CompileOptions::new().with_plan(plan)).unwrap()
}

fn with_optional_profile(options: CompileOptions, profile: Option<Profile>) -> CompileOptions {
    match profile {
        Some(profile) => options.with_profile(profile),
        None => options,
    }
}

/// Loader failures are invalid IR; anything the loader accepts must also pass the crate.
fn compile_ir_vector(v: &Json) -> Result<Codec, ErrorCode> {
    let node = node_of(&v["ir"]).map_err(|_| ErrorCode::Ir)?;
    let compiled = match v.get("profile") {
        None => Codec::compile(node, CompileOptions::new().with_pack(false)),
        Some(profile) => {
            let profile = match profile {
                Json::Null => None,
                profile => Some(profile_of(profile).map_err(|_| ErrorCode::Ir)?),
            };
            Codec::compile(
                node,
                with_optional_profile(
                    CompileOptions::new()
                        .with_plan(Plan::Columnar)
                        .with_pack(false),
                    profile,
                ),
            )
        }
    };
    compiled.map_err(|error| error.code())
}

#[test]
fn ir_vectors() {
    let file = load("ir.json");
    for v in file["invalid"].as_array().unwrap() {
        let name = v["name"].as_str().unwrap();
        let Err(code) = compile_ir_vector(v) else {
            panic!("{name}: expected IR compilation failure");
        };
        assert_eq!(code, ErrorCode::Ir, "{name}");
        assert_eq!(code.as_str(), v["error"].as_str().unwrap(), "{name}");
    }
    for v in file["valid"].as_array().unwrap() {
        let name = v["name"].as_str().unwrap();
        compile_ir_vector(v).unwrap_or_else(|code| panic!("{name}: {}", code.as_str()));
    }
}

fn run_valid(file: &Json, section: &str, plan: Plan) {
    for v in file[section].as_array().unwrap() {
        let name = v["name"].as_str().unwrap();
        let codec = compile(&v["ir"], plan);
        let value = value_of(&v["value"]);
        let encoded = codec
            .encode_body(&value)
            .unwrap_or_else(|e| panic!("{name}: encode failed: {e}"));
        assert_eq!(
            to_hex(&encoded),
            v["hex"].as_str().unwrap(),
            "{name}: bytes"
        );
        let decoded = codec
            .decode_body(&from_hex(v["hex"].as_str().unwrap()))
            .unwrap();
        assert!(deep_eq(&decoded, &value), "{name}: decode mismatch");
    }
}

fn run_invalid_decode(file: &Json, plan: Plan) {
    for v in file["invalidDecode"].as_array().unwrap() {
        let name = v["name"].as_str().unwrap();
        let codec = compile(&v["ir"], plan);
        let errcode = codec
            .decode_body(&from_hex(v["hex"].as_str().unwrap()))
            .expect_err(&format!("{name}: expected decode failure"))
            .code()
            .as_str()
            .to_owned();
        let expected = v["error"].as_str().unwrap();
        if !cfg!(feature = "deflate") && expected == "packed" {
            assert_eq!(errcode, "unsupported", "{name}");
        } else {
            assert_eq!(errcode, expected, "{name}");
        }
    }
}

fn run_invalid_encode(file: &Json, plan: Plan) {
    for v in file["invalidEncode"].as_array().unwrap() {
        let name = v["name"].as_str().unwrap();
        if v["value"].get("$surrogate").is_some() {
            continue; // Rust strings cannot hold lone surrogates; the input is unrepresentable
        }
        let codec = compile(&v["ir"], plan);
        let errcode = codec
            .encode_body(&value_of(&v["value"]))
            .expect_err(&format!("{name}: expected encode failure"))
            .code()
            .as_str()
            .to_owned();
        assert_eq!(errcode, v["error"].as_str().unwrap(), "{name}");
    }
}

#[test]
fn row_vectors() {
    let file = load("vectors.json");
    run_valid(&file, "valid", Plan::Row);
    run_invalid_decode(&file, Plan::Row);
    run_invalid_encode(&file, Plan::Row);
}

#[test]
fn columnar_vectors() {
    let file = load("columnar.json");
    run_valid(&file, "valid", Plan::Columnar);
    run_invalid_decode(&file, Plan::Columnar);
    run_invalid_encode(&file, Plan::Columnar);
    for v in file["packedDecode"].as_array().unwrap() {
        let codec = compile(&v["ir"], Plan::Columnar);
        if !cfg!(feature = "deflate") {
            assert_unsupported(&codec, v);
            continue;
        }
        let decoded = codec
            .decode_body(&from_hex(v["hex"].as_str().unwrap()))
            .unwrap();
        assert!(deep_eq(&decoded, &value_of(&v["value"])), "{}", v["name"]);
    }
}

fn assert_unsupported(codec: &Codec, vector: &Json) {
    let body = from_hex(vector["hex"].as_str().unwrap());
    assert_eq!(
        codec.decode_body(&body).unwrap_err().code(),
        ErrorCode::Unsupported,
        "{}",
        vector["name"]
    );
}

fn limits_codec(vector: &Json) -> Codec {
    let plan = match vector["plan"].as_str().unwrap() {
        "row" => Plan::Row,
        "columnar" => Plan::Columnar,
        other => panic!("unknown plan {other}"),
    };
    codec_with_limits(vector, plan)
}

fn codec_with_limits(vector: &Json, plan: Plan) -> Codec {
    let mut limits = Limits::default();
    if let Some(overrides) = vector.get("limits") {
        for (key, value) in overrides.as_object().unwrap() {
            let value = value.as_u64().unwrap();
            match key.as_str() {
                "maxDepth" => limits.max_depth = u32::try_from(value).unwrap(),
                "maxItems" => limits.max_items = value,
                "maxByteLength" => limits.max_byte_length = value,
                "maxAmplification" => limits.max_amplification = value,
                "maxTotalItems" => limits.max_total_items = value,
                "maxTotalBytes" => limits.max_total_bytes = value,
                "maxByteAmplification" => limits.max_byte_amplification = value,
                other => panic!("unknown limit {other}"),
            }
        }
    }
    let profile = vector.get("profile").map(profile_of).transpose().unwrap();
    let inflate = vector
        .get("inflate")
        .is_none_or(|value| value.as_bool().unwrap());
    Codec::compile(
        node_of(&vector["ir"]).unwrap(),
        with_optional_profile(
            CompileOptions::new()
                .with_plan(plan)
                .with_limits(limits)
                .with_pack(inflate),
            profile,
        ),
    )
    .unwrap()
}

#[test]
fn limits_vectors() {
    run_limit_vectors(&load("limits.json"));
}

#[test]
fn byte_budget_vectors() {
    run_limit_vectors(&load("bytes.json"));
}

fn run_limit_vectors(file: &Json) {
    for section in [
        "valid",
        "invalidDecode",
        "invalidEncode",
        "decodeOnly",
        "packedDecode",
    ] {
        let Some(vectors) = file.get(section) else {
            continue;
        };
        for vector in vectors.as_array().unwrap() {
            let name = vector["name"].as_str().unwrap();
            let codec = limits_codec(vector);
            // Without inflate, the decoder stops before the blob length.
            if !cfg!(feature = "deflate")
                && (section == "packedDecode"
                    || name == "packed-blob-length-over-max-byte-length-before-read")
            {
                assert_unsupported(&codec, vector);
                continue;
            }
            match section {
                "valid" => {
                    let value = value_of(&vector["value"]);
                    let body = from_hex(vector["hex"].as_str().unwrap());
                    assert_eq!(
                        codec
                            .encode_body(&value)
                            .unwrap_or_else(|e| panic!("{name}: {e}")),
                        body,
                        "{name}: bytes"
                    );
                    let decoded = codec
                        .decode_body(&body)
                        .unwrap_or_else(|e| panic!("{name}: {e}"));
                    assert!(deep_eq(&decoded, &value), "{name}: decode mismatch");
                }
                "invalidDecode" => {
                    let error = codec
                        .decode_body(&from_hex(vector["hex"].as_str().unwrap()))
                        .expect_err(name);
                    assert_eq!(
                        error.code().as_str(),
                        vector["error"].as_str().unwrap(),
                        "{name}"
                    );
                }
                "invalidEncode" => {
                    let value = value_of(&vector["value"]);
                    let expected = vector["error"].as_str().unwrap();
                    assert_eq!(
                        codec.encode_body(&value).expect_err(name).code().as_str(),
                        expected,
                        "{name}"
                    );
                    assert_eq!(
                        codec.encode(&value).expect_err(name).code().as_str(),
                        expected,
                        "{name}"
                    );
                }
                "decodeOnly" | "packedDecode" => {
                    let value = value_of(&vector["value"]);
                    let decoded = codec
                        .decode_body(&from_hex(vector["hex"].as_str().unwrap()))
                        .unwrap_or_else(|e| panic!("{name}: {e}"));
                    assert!(deep_eq(&decoded, &value), "{name}: decode mismatch");
                    if section == "decodeOnly" {
                        assert_eq!(
                            codec.encode_body(&value).expect_err(name).code().as_str(),
                            "limit",
                            "{name}"
                        );
                    }
                }
                _ => unreachable!(),
            }
        }
    }
}

#[test]
fn columnar_hostile_count_fails_before_decoding_columns() {
    let ir = Node::Array {
        element: Box::new(Node::Struct(
            ["a", "b"]
                .into_iter()
                .map(|name| Field {
                    name: name.into(),
                    ty: Node::Int {
                        min: None,
                        max: None,
                    },
                    optional: false,
                    nullable: false,
                })
                .collect(),
        )),
        length: None,
    };
    let codec = Codec::compile(
        ir,
        CompileOptions::new()
            .with_plan(Plan::Columnar)
            .with_pack(false),
    )
    .unwrap();
    let rem = 2042 - 4;
    let count = 4096 * (rem + 1);
    let mut body = Vec::new();
    let mut rest = count;
    while rest >= 0x80 {
        body.push((rest & 0x7f) as u8 | 0x80);
        rest >>= 7;
    }
    body.push(rest as u8);
    assert_eq!(body.len(), 4);
    body.extend_from_slice(&[0x02, 0x00, 0x00, 0xff]);
    body.resize(2042, 0);
    assert_eq!(
        codec.decode_body(&body).unwrap_err().code().as_str(),
        "limit"
    );
}

#[test]
fn packed_without_inflate_fails_closed() {
    let file = load("columnar.json");
    let v = &file["packedDecode"][0];
    let codec = Codec::compile(
        node_of(&v["ir"]).unwrap(),
        CompileOptions::new()
            .with_plan(Plan::Columnar)
            .with_pack(false),
    )
    .unwrap();
    let e = codec
        .decode_body(&from_hex(v["hex"].as_str().unwrap()))
        .unwrap_err();
    assert_eq!(e.code().as_str(), "unsupported");
}

#[test]
fn packed_string_column_before_truncated_int_column() {
    let file = load("columnar.json");
    let vector = &file["packedDecode"][0];
    let mut ir = node_of(&vector["ir"]).unwrap();
    let Node::Array { element, .. } = &mut ir else {
        unreachable!();
    };
    let Node::Struct(fields) = element.as_mut() else {
        unreachable!();
    };
    fields.push(Field {
        name: "n".into(),
        ty: Node::Int {
            min: None,
            max: None,
        },
        optional: false,
        nullable: false,
    });
    let codec = Codec::compile(ir, CompileOptions::new().with_plan(Plan::Columnar)).unwrap();
    let mut body = from_hex(vector["hex"].as_str().unwrap());
    assert_eq!(body[1], 0x02);
    body.extend_from_slice(&[0x00, 0x02, 0x04]);
    let value = value_of(&serde_json::json!([{"s": "hi", "n": 1}, {"s": "yo", "n": 2}]));
    if !cfg!(feature = "deflate") {
        assert_eq!(
            codec.decode_body(&body).unwrap_err().code(),
            ErrorCode::Unsupported
        );
        return;
    }
    assert!(deep_eq(&codec.decode_body(&body).unwrap(), &value));
    *body.last_mut().unwrap() = 0x80;
    assert_eq!(
        codec.decode_body(&body).unwrap_err().code().as_str(),
        "truncated"
    );
}

#[test]
fn packed_string_column_validates_each_utf8_slice() {
    let file = load("columnar.json");
    let codec = compile(&file["packedDecode"][0]["ir"], Plan::Columnar);
    let valid = from_hex("0202000207010200fdffc3a9");
    if !cfg!(feature = "deflate") {
        for body in [valid, from_hex("0202010107010200fdffc3a9")] {
            assert_eq!(
                codec.decode_body(&body).unwrap_err().code(),
                ErrorCode::Unsupported
            );
        }
        return;
    }
    let value = value_of(&serde_json::json!([{"s": ""}, {"s": "é"}]));
    assert!(deep_eq(&codec.decode_body(&valid).unwrap(), &value));
    let invalid = from_hex("0202010107010200fdffc3a9");
    let error = codec.decode_body(&invalid).unwrap_err();
    assert_eq!(error.code().as_str(), "utf8");
    assert_eq!(error.message(), "$[].s[0]: invalid UTF-8");
}

#[test]
fn columnar_enum_optional_nullable_round_trip() {
    let ir = Node::Array {
        element: Box::new(Node::Struct(vec![Field {
            name: "e".into(),
            ty: Node::Enum(vec!["x".into(), "y".into(), "雪".into()]),
            optional: true,
            nullable: true,
        }])),
        length: None,
    };
    let codec = Codec::compile(
        ir,
        CompileOptions::new()
            .with_plan(Plan::Columnar)
            .with_pack(false),
    )
    .unwrap();
    for rows in [
        serde_json::json!([{}, {"e": null}, {"e": "雪"}, {"e": "x"}, {"e": "y"}, {"e": "雪"}]),
        serde_json::json!([{}, {"e": null}]),
        serde_json::json!([]),
    ] {
        let value = value_of(&rows);
        let body = codec.encode_body(&value).unwrap();
        assert!(deep_eq(&codec.decode_body(&body).unwrap(), &value));
    }
}

#[test]
fn row_array_of_columnar_arrays_enforces_one_bit_floor() {
    let ir = Node::Array {
        element: Box::new(Node::Array {
            element: Box::new(Node::Struct(vec![Field {
                name: "e".into(),
                ty: Node::Enum(vec!["x".into()]),
                optional: false,
                nullable: false,
            }])),
            length: Some(2),
        }),
        length: None,
    };
    let codec = Codec::compile(
        ir,
        CompileOptions::new()
            .with_plan(Plan::Columnar)
            .with_pack(false),
    )
    .unwrap();
    let value = value_of(&serde_json::json!([
        [{"e": "x"}, {"e": "x"}],
        [{"e": "x"}, {"e": "x"}],
        [{"e": "x"}, {"e": "x"}],
    ]));
    assert_eq!(
        codec.encode_body(&value).unwrap_err().code().as_str(),
        "limit"
    );
    assert_eq!(
        codec.decode_body(&[0x03]).unwrap_err().code().as_str(),
        "limit"
    );
    let empty = Value::Array(Vec::new());
    let body = codec.encode_body(&empty).unwrap();
    assert_eq!(body, [0x00]);
    assert_eq!(codec.decode_body(&body).unwrap(), empty);
}

#[test]
fn fingerprints() {
    let file = load("fingerprints.json");
    for case in file["cases"].as_array().unwrap() {
        let plan = match case["plan"].as_str().unwrap() {
            "row" => Plan::Row,
            _ => Plan::Columnar,
        };
        let profile = case
            .get("profile")
            .filter(|profile| !profile.is_null())
            .map(profile_of)
            .transpose()
            .unwrap();
        let canonical = serialize_artifact(&node_of(&case["ir"]).unwrap(), plan, profile.as_ref());
        assert_eq!(
            canonical,
            case["canonical"].as_str().unwrap(),
            "{}",
            case["name"]
        );
        assert_eq!(
            to_hex(&fingerprint_of(&canonical)),
            case["fingerprint"].as_str().unwrap(),
            "{}",
            case["name"]
        );
        let codec = Codec::compile(
            node_of(&case["ir"]).unwrap(),
            with_optional_profile(
                CompileOptions::new().with_plan(plan).with_pack(false),
                profile,
            ),
        )
        .unwrap();
        assert_eq!(codec.artifact(), canonical, "{}", case["name"]);
        assert_eq!(
            codec.fingerprint(),
            case["fingerprint"].as_str().unwrap(),
            "{}",
            case["name"]
        );
    }
}

#[test]
fn envelope_roundtrip() {
    let file = load("vectors.json");
    let v = &file["valid"][0];
    let codec = compile(&v["ir"], Plan::Row);
    let value = value_of(&v["value"]);
    let wire = codec.encode(&value).unwrap();
    assert_eq!(
        wire.len(),
        hyperfly_core::HEADER_SIZE + from_hex(v["hex"].as_str().unwrap()).len()
    );
    assert!(deep_eq(&codec.decode(&wire).unwrap(), &value));
    let other = compile(&file["valid"][3]["ir"], Plan::Row);
    assert_eq!(
        other.decode(&wire).unwrap_err().code().as_str(),
        "fingerprint"
    );
}

fn profile_of(json: &Json) -> Result<Profile, String> {
    fn object<'a>(
        value: &'a Json,
        path: &str,
    ) -> Result<&'a serde_json::Map<String, Json>, String> {
        value
            .as_object()
            .ok_or_else(|| format!("{path} must be an object"))
    }

    fn keys(
        object: &serde_json::Map<String, Json>,
        path: &str,
        allowed: &[&str],
        required: &[&str],
    ) -> Result<(), String> {
        for key in object.keys() {
            if !allowed.contains(&key.as_str()) {
                return Err(format!("{path}: unknown key {key}"));
            }
        }
        for key in required {
            if !object.contains_key(*key) {
                return Err(format!("{path}: missing key {key}"));
            }
        }
        Ok(())
    }

    fn portable_string(value: &Json, path: &str) -> Result<String, String> {
        value
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("{path} must be a string"))
    }

    let root = object(json, "profile document")?;
    keys(
        root,
        "profile document",
        &["version", "shared", "hints"],
        &["version", "shared"],
    )?;
    if let Some(hints) = root.get("hints") {
        object(hints, "profile hints")?;
    }
    let version = natural(&root["version"])
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(|| "profile version must be an integer".to_owned())?;
    let shared = object(&root["shared"], "profile shared")?;
    keys(shared, "profile shared", &["columns"], &["columns"])?;
    let raw_columns = shared["columns"]
        .as_array()
        .ok_or_else(|| "profile shared.columns must be an array".to_owned())?;

    let mut columns = Vec::with_capacity(raw_columns.len());
    for (column_index, raw_column) in raw_columns.iter().enumerate() {
        let path = format!("profile shared.columns[{column_index}]");
        let column = object(raw_column, &path)?;
        if version == 1 {
            keys(column, &path, &["leaf", "dict"], &["leaf", "dict"])?;
        } else {
            keys(
                column,
                &path,
                &["leaf", "dict", "grammar", "derived"],
                &["leaf"],
            )?;
        }
        let leaf = natural(&column["leaf"])
            .and_then(|value| usize::try_from(value).ok())
            .ok_or_else(|| format!("{path}.leaf must be a non-negative integer"))?;

        let dict = match column.get("dict") {
            None => None,
            Some(raw) => {
                let entries = raw
                    .as_array()
                    .ok_or_else(|| format!("{path}.dict must be an array"))?;
                Some(
                    entries
                        .iter()
                        .enumerate()
                        .map(|(i, entry)| portable_string(entry, &format!("{path}.dict[{i}]")))
                        .collect::<Result<Vec<_>, _>>()?,
                )
            }
        };

        let grammar = match column.get("grammar") {
            None => None,
            Some(raw) => {
                let tokens = raw
                    .as_array()
                    .ok_or_else(|| format!("{path}.grammar must be an array"))?;
                let mut grammar = Vec::with_capacity(tokens.len());
                for (token_index, raw_token) in tokens.iter().enumerate() {
                    let token_path = format!("{path}.grammar[{token_index}]");
                    let token = object(raw_token, &token_path)?;
                    if token.len() != 1
                        || (!token.contains_key("lit") && !token.contains_key("num"))
                    {
                        return Err(format!("{token_path} must hold exactly one of lit or num"));
                    }
                    if let Some(literal) = token.get("lit") {
                        grammar.push(GrammarToken::Lit(portable_string(
                            literal,
                            &format!("{token_path}.lit"),
                        )?));
                        continue;
                    }
                    let num_path = format!("{token_path}.num");
                    let num = object(&token["num"], &num_path)?;
                    keys(
                        num,
                        &num_path,
                        &["base", "len", "case"],
                        &["base", "len", "case"],
                    )?;
                    let base = natural(&num["base"])
                        .and_then(|value| u32::try_from(value).ok())
                        .ok_or_else(|| format!("{num_path}.base must be an integer"))?;
                    let len = natural(&num["len"])
                        .and_then(|value| u32::try_from(value).ok())
                        .ok_or_else(|| format!("{num_path}.len must be an integer"))?;
                    let case = match num["case"].as_str() {
                        Some("lower") => GrammarCase::Lower,
                        Some("upper") => GrammarCase::Upper,
                        _ => return Err(format!("{num_path}.case must be lower or upper")),
                    };
                    grammar.push(GrammarToken::Num(GrammarNum { base, len, case }));
                }
                Some(grammar)
            }
        };

        let derived = match column.get("derived") {
            None => None,
            Some(raw) => {
                let derived_path = format!("{path}.derived");
                let derived = object(raw, &derived_path)?;
                keys(
                    derived,
                    &derived_path,
                    &["source", "values"],
                    &["source", "values"],
                )?;
                let source = natural(&derived["source"])
                    .and_then(|value| usize::try_from(value).ok())
                    .ok_or_else(|| {
                        format!("{derived_path}.source must be a non-negative integer")
                    })?;
                let raw_values = derived["values"]
                    .as_array()
                    .ok_or_else(|| format!("{derived_path}.values must be an array"))?;
                let values = raw_values
                    .iter()
                    .enumerate()
                    .map(|(i, value)| {
                        portable_string(value, &format!("{derived_path}.values[{i}]"))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Some(Derivation { source, values })
            }
        };
        let mut column = ProfileColumn::new(leaf);
        column.dict = dict;
        column.grammar = grammar;
        column.derived = derived;
        columns.push(column);
    }
    Ok(Profile::new(version, columns))
}

fn profiled_codec(v: &Json, with_profile: bool) -> Codec {
    let profile = if with_profile {
        Some(profile_of(&v["profile"]).unwrap())
    } else {
        None
    };
    Codec::compile(
        node_of(&v["ir"]).unwrap(),
        with_optional_profile(
            CompileOptions::new()
                .with_plan(Plan::Columnar)
                .with_pack(false),
            profile,
        ),
    )
    .unwrap()
}

#[test]
fn profiled_vectors() {
    let file = load("columnar.json");
    let profiled = &file["profiled"];

    for v in profiled["valid"].as_array().unwrap() {
        let name = v["name"].as_str().unwrap();
        let codec = profiled_codec(v, true);
        let value = value_of(&v["value"]);
        let encoded = codec
            .encode_body(&value)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            to_hex(&encoded),
            v["hex"].as_str().unwrap(),
            "{name}: bytes"
        );
        assert!(
            deep_eq(
                &codec
                    .decode_body(&from_hex(v["hex"].as_str().unwrap()))
                    .unwrap(),
                &value
            ),
            "{name}"
        );
    }

    for v in profiled["decodeOnly"].as_array().unwrap() {
        let name = v["name"].as_str().unwrap();
        let codec = profiled_codec(v, true);
        let decoded = codec
            .decode_body(&from_hex(v["hex"].as_str().unwrap()))
            .unwrap();
        assert!(deep_eq(&decoded, &value_of(&v["value"])), "{name}");
    }

    for v in profiled["invalidDecode"].as_array().unwrap() {
        let name = v["name"].as_str().unwrap();
        let codec = profiled_codec(v, true);
        let e = codec
            .decode_body(&from_hex(v["hex"].as_str().unwrap()))
            .expect_err(name);
        assert_eq!(e.code().as_str(), v["error"].as_str().unwrap(), "{name}");
    }

    for v in profiled["requiresProfile"].as_array().unwrap() {
        let name = v["name"].as_str().unwrap();
        let codec = profiled_codec(v, false);
        let e = codec
            .decode_body(&from_hex(v["hex"].as_str().unwrap()))
            .expect_err(name);
        assert_eq!(e.code().as_str(), v["error"].as_str().unwrap(), "{name}");
    }

    for v in profiled["invalidProfile"].as_array().unwrap() {
        let name = v["name"].as_str().unwrap();
        let code = match profile_of(&v["profile"]) {
            Err(_) => "ir",
            Ok(profile) => match Codec::compile(
                node_of(&v["ir"]).unwrap(),
                CompileOptions::new()
                    .with_plan(Plan::Columnar)
                    .with_pack(false)
                    .with_profile(profile),
            ) {
                Ok(_) => panic!("{name}: expected profile compilation failure"),
                Err(error) => error.code().as_str(),
            },
        };
        assert_eq!(code, v["error"].as_str().unwrap(), "{name}");
    }
}

#[test]
fn profiled_values_obey_total_byte_budget() {
    fn decoded_bytes(value: &Value) -> u64 {
        match value {
            Value::Str(s) => s.len() as u64,
            Value::Bytes(bytes) => bytes.len() as u64,
            Value::Array(values) => values.iter().map(decoded_bytes).sum(),
            Value::Object(fields) => fields.iter().map(|(_, v)| decoded_bytes(v)).sum(),
            _ => 0,
        }
    }

    let file = load("columnar.json");
    for vector in file["profiled"]["valid"].as_array().unwrap() {
        let name = vector["name"].as_str().unwrap();
        let value = value_of(&vector["value"]);
        let total = decoded_bytes(&value);
        if total == 0 {
            continue;
        }
        let body = from_hex(vector["hex"].as_str().unwrap());
        for cap in [total, total - 1] {
            let mut limits = Limits::default();
            limits.max_total_bytes = cap;
            let codec = Codec::compile(
                node_of(&vector["ir"]).unwrap(),
                CompileOptions::new()
                    .with_plan(Plan::Columnar)
                    .with_limits(limits)
                    .with_pack(false)
                    .with_profile(profile_of(&vector["profile"]).unwrap()),
            )
            .unwrap();
            if cap == total {
                assert_eq!(codec.encode_body(&value).expect(name), body, "{name}");
                assert!(
                    deep_eq(&codec.decode_body(&body).expect(name), &value),
                    "{name}"
                );
            } else {
                assert_eq!(
                    codec.encode_body(&value).expect_err(name).code(),
                    ErrorCode::Limit,
                    "{name}"
                );
                assert_eq!(
                    codec.encode(&value).expect_err(name).code(),
                    ErrorCode::Limit,
                    "{name}"
                );
                assert_eq!(
                    codec.decode_body(&body).expect_err(name).code(),
                    ErrorCode::Limit,
                    "{name}"
                );
            }
        }
    }
}

#[test]
fn zero_sign() {
    let zero = Codec::compile(
        Node::Literal(Literal::Int(0)),
        CompileOptions::new().with_pack(false),
    )
    .unwrap();
    for value in [Value::Int(0), Value::Float(0.0), Value::Float(-0.0)] {
        assert_eq!(zero.encode_body(&value).unwrap(), Vec::<u8>::new());
    }
    assert_eq!(
        zero.encode_body(&Value::Float(1.0))
            .unwrap_err()
            .code()
            .as_str(),
        "type"
    );
    let negative = node_of(&serde_json::json!({"kind": "literal", "value": -0.0})).unwrap();
    assert_eq!(negative, Node::Literal(Literal::Int(0)));

    let float = Codec::compile(Node::Float64, CompileOptions::new().with_pack(false)).unwrap();
    let body = float.encode_body(&Value::Float(-0.0)).unwrap();
    assert_eq!(body, vec![0; 8]);
    let Value::Float(decoded) = float.decode_body(&body).unwrap() else {
        panic!("float64 decodes to a float");
    };
    assert!(decoded == 0.0 && decoded.is_sign_positive());
}

#[test]
fn columnar_bytes_and_literal_leaves_round_trip() {
    let field = |name: &str, ty: Node, optional: bool| Field {
        name: name.into(),
        ty,
        optional,
        nullable: false,
    };
    let ir = Node::Array {
        element: Box::new(Node::Struct(vec![
            field("l", Node::Literal(Literal::Str("x".into())), false),
            field("y", Node::Bytes, true),
            field(
                "n",
                Node::Int {
                    min: None,
                    max: None,
                },
                false,
            ),
        ])),
        length: None,
    };
    let codec = Codec::compile(
        ir,
        CompileOptions::new()
            .with_plan(Plan::Columnar)
            .with_pack(false),
    )
    .unwrap();
    let rows: Vec<Value> = (0..5)
        .map(|i| {
            let mut row = vec![("l".to_owned(), Value::Str("x".into()))];
            if i % 2 == 0 {
                row.push(("y".to_owned(), Value::Bytes(vec![i as u8; i])));
            }
            row.push(("n".to_owned(), Value::Int(i as i64)));
            Value::Object(row)
        })
        .collect();
    let value = Value::Array(rows);
    let body = codec.encode_body(&value).unwrap();
    assert!(deep_eq(&codec.decode_body(&body).unwrap(), &value));
    let truncated = codec.decode_body(&body[..body.len() - 1]).unwrap_err();
    assert_eq!(truncated.code().as_str(), "truncated");
}

#[test]
fn pooled_ir_vectors() {
    let file = load("pooled.json");
    let options = CompileOptions::new().with_plan(Plan::Pooled);
    for v in file["validIR"].as_array().unwrap() {
        let name = &v["name"];
        let codec = Codec::compile(node_of(&v["ir"]).unwrap(), options.clone())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(codec.artifact(), v["canonical"], "{name}");
        assert_eq!(codec.fingerprint(), v["fingerprint"], "{name}");
    }
    for v in file["invalidIR"].as_array().unwrap() {
        let result = node_of(&v["ir"])
            .map_err(|_| ErrorCode::Ir)
            .and_then(|ir| Codec::compile(ir, options.clone()).map_err(|e| e.code()));
        assert_eq!(result.unwrap_err().as_str(), v["error"], "{}", v["name"]);
    }
}

#[test]
fn pooled_encode_vectors() {
    let file = load("pooled.json");
    for v in file["valid"].as_array().unwrap() {
        let name = &v["name"];
        let codec = codec_with_limits(v, Plan::Pooled);
        assert_eq!(codec.fingerprint(), v["fingerprint"], "{name}");
        let bytes = codec
            .encode_body(&value_of(&v["value"]))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(to_hex(&bytes), v["hex"], "{name}");
    }
    for v in file["invalidEncode"].as_array().unwrap() {
        let codec = codec_with_limits(v, Plan::Pooled);
        // Rust strings cannot contain a lone surrogate, even as a map key.
        let value = &v["value"];
        if let Some(units) = value
            .get("$utf16")
            .or_else(|| value["$entries"][0][0].get("$utf16"))
        {
            let units: Vec<_> = units
                .as_array()
                .unwrap()
                .iter()
                .map(|n| u16::try_from(n.as_u64().unwrap()).unwrap())
                .collect();
            assert!(String::from_utf16(&units).is_err());
            assert_eq!(v["error"], "utf8");
            continue;
        }
        let error = codec.encode_body(&value_of(value)).unwrap_err();
        assert_eq!(error.code().as_str(), v["error"], "{}", v["name"]);
    }
}

#[test]
fn pooled_decode_vectors() {
    let file = load("pooled.json");
    for v in file["valid"].as_array().unwrap() {
        let name = &v["name"];
        let codec = codec_with_limits(v, Plan::Pooled);
        let body = from_hex(v["hex"].as_str().unwrap());
        let value = codec
            .decode_body(&body)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(deep_eq(&value, &value_of(&v["value"])), "{name}: {value:?}");
        assert_eq!(codec.encode_body(&value).unwrap(), body, "{name}");
    }
    for v in file["invalidDecode"].as_array().unwrap() {
        let codec = codec_with_limits(v, Plan::Pooled);
        let error = codec
            .decode_body(&from_hex(v["hex"].as_str().unwrap()))
            .unwrap_err();
        assert_eq!(error.code().as_str(), v["error"], "{}", v["name"]);
    }
}
