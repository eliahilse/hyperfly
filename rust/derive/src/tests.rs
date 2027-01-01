//! What the derive refuses, and that its message names the place.

use super::expand;

/// The message for a type that must not compile.
fn refused(source: &str) -> String {
    match expand(syn::parse_str(source).unwrap(), true) {
        Ok(_) => panic!("compiles: {source}"),
        Err(error) => error.to_string(),
    }
}

fn accepted(source: &str) {
    if let Err(error) = expand(syn::parse_str(source).unwrap(), true) {
        panic!("{error}: {source}");
    }
}

/// A struct with one field that has these attributes.
fn field(attributes: &str) -> String {
    format!("struct S {{ {attributes} width: f64 }}")
}

#[test]
fn a_field_attribute_without_a_schema_is_refused_by_name() {
    for (attribute, key) in [
        (r#"with = "path""#, "with"),
        (r#"serialize_with = "path""#, "serialize_with"),
        (r#"deserialize_with = "path""#, "deserialize_with"),
        (r#"alias = "w""#, "alias"),
        ("skip_serializing", "skip_serializing"),
        ("skip_deserializing", "skip_deserializing"),
        ("borrow", "borrow"),
        (r#"getter = "path""#, "getter"),
        (r#"brand_new(a = "b")"#, "brand_new"),
    ] {
        let message = refused(&field(&format!("#[serde({attribute})]")));
        assert!(message.contains(&format!("`{key}`")), "{message}");
        assert!(message.contains("field `width`"), "{message}");
        // The other attributes of the field still count when this one is waved through.
        accepted(&field(&format!(
            "#[serde({attribute}, default)] #[hyperfly(ignore_serde)]"
        )));
        accepted(&field(&format!("#[serde({attribute})] #[hyperfly(skip)]")));
    }
}

#[test]
fn a_conversion_replaces_code_only_serde_can_run() {
    accepted(&field(
        r#"#[serde(with = "path")] #[hyperfly(via = "Text")]"#,
    ));
    let message = refused(&field(r#"#[serde(alias = "w")] #[hyperfly(via = "Text")]"#));
    assert!(message.contains("`alias`"), "{message}");
}

#[test]
fn what_happens_to_null_can_be_said_in_place_of_code() {
    let option = |attributes: &str| format!("struct S {{ {attributes} width: Option<f64> }}");
    accepted(&option(
        r#"#[serde(deserialize_with = "path")] #[hyperfly(required)]"#,
    ));
    accepted(&option("#[hyperfly(required)]"));
    accepted(&option(
        r#"#[serde(default, deserialize_with = "path")] #[hyperfly(keep_null)]"#,
    ));
    accepted(&option(
        r#"#[serde(default, skip_serializing_if = "p", with = "path")] #[hyperfly(keep_null)]"#,
    ));
    accepted(
        r#"#[serde(default)] struct S { #[serde(deserialize_with = "path")] #[hyperfly(keep_null)] a: X }"#,
    );
    // What the attribute does not speak of is refused as ever.
    for attribute in ["with", "serialize_with"] {
        let message = refused(&option(&format!(
            "#[serde({attribute} = \"path\")] #[hyperfly(required)]"
        )));
        assert!(message.contains(&format!("`{attribute}`")), "{message}");
    }
    let message = refused(&option(
        r#"#[serde(default, serialize_with = "path")] #[hyperfly(keep_null)]"#,
    ));
    assert!(message.contains("`serialize_with`"), "{message}");
    // The message for the code alone names both ways out.
    let message = refused(&option(r#"#[serde(deserialize_with = "path")]"#));
    assert!(message.contains("hyperfly(required)"), "{message}");
    assert!(message.contains("hyperfly(keep_null)"), "{message}");
}

#[test]
fn what_a_missing_field_reads_as_is_said_once() {
    let refuse = |attributes: &str, reason: &str| {
        let message = refused(&field(attributes));
        assert!(message.contains("field `width`"), "{message}");
        assert!(message.contains(reason), "{message}");
    };
    refuse("#[serde(default)] #[hyperfly(required)]", "has a default");
    refuse(
        r#"#[serde(default = "path")] #[hyperfly(required)]"#,
        "has a default",
    );
    refuse(
        r#"#[serde(skip_serializing_if = "path")] #[hyperfly(required)]"#,
        "leaves it out",
    );
    refuse("#[hyperfly(required, keep_null)]", "missing field");
    refuse(r#"#[hyperfly(keep_null, via = "Text")]"#, "is converted");
    refuse(
        "#[hyperfly(keep_null, null_if_not_finite)]",
        "null would mean two things",
    );
    // A missing field reads as its default, which the blank value would hide.
    refuse(
        r#"#[serde(default)] #[hyperfly(blank = "path")]"#,
        "`blank`",
    );
    refuse(r#"#[hyperfly(keep_null, blank = "path")]"#, "`blank`");
    refuse(r#"#[hyperfly(required, blank = "path")]"#, "`blank`");
    accepted(&field(r#"#[hyperfly(blank = "path")]"#));
    // serde reports the missing field that this one would read as `None`.
    for key in ["with", "deserialize_with"] {
        refuse(
            &format!(r#"#[serde({key} = "path")] #[hyperfly(keep_null)]"#),
            "serde(default)",
        );
        accepted(&field(&format!(
            r#"#[serde({key} = "path")] #[hyperfly(keep_null, ignore_serde)]"#
        )));
    }
    let message = refused("#[serde(default)] struct S { #[hyperfly(required)] width: X }");
    assert!(message.contains("has a default"), "{message}");
    for attribute in ["required", "keep_null"] {
        let message = refused(&format!(
            "struct S {{ #[serde(flatten)] #[hyperfly({attribute})] inner: Inner }}"
        ));
        assert!(message.contains("`inner`"), "{message}");
        // A field that stays at home may say what it likes.
        accepted(&format!(
            "#[hyperfly(only(a))] struct S {{ a: u8, #[hyperfly({attribute})] b: X }}"
        ));
    }
}

#[test]
fn names_must_be_one_and_portable() {
    accepted(&field(
        r#"#[serde(rename(serialize = "w", deserialize = "w"))]"#,
    ));
    let message = refused(&field(
        r#"#[serde(rename(serialize = "w", deserialize = "v"))]"#,
    ));
    assert!(
        message.contains("one name for both directions"),
        "{message}"
    );
    for name in ["", "__proto__", "0", "17", "4294967294"] {
        let message = refused(&field(&format!("#[serde(rename = \"{name}\")]")));
        assert!(
            message.contains(&format!("`{name}` cannot be the name")),
            "{message}"
        );
    }
    for name in ["01", "4294967295", "x0", "-1"] {
        accepted(&field(&format!("#[serde(rename = \"{name}\")]")));
    }
    let message = refused(r#"struct S { a: u8, #[serde(rename = "a")] b: u8 }"#);
    assert!(message.contains("two fields are named `a`"), "{message}");
    let message = refused(r#"enum E { A, #[serde(rename = "A")] B }"#);
    assert!(message.contains("two variants are named `A`"), "{message}");
    let message = refused(r#"#[serde(rename_all = "camel")] struct S { a: u8 }"#);
    assert!(message.contains("rename rule"), "{message}");
}

#[test]
fn conversions_need_both_directions() {
    for one in [r#"from = "u8""#, r#"try_from = "u8""#, r#"into = "u8""#] {
        let message = refused(&format!("#[serde({one})] struct S {{ a: u8 }}"));
        assert!(message.contains("both directions"), "{message}");
    }
    let message = refused(r#"#[serde(from = "u8", into = "u16")] struct S { a: u8 }"#);
    assert!(
        message.contains("one type for both directions"),
        "{message}"
    );
    accepted(r#"#[serde(try_from = "u8", into = "u8")] struct S { a: u8 }"#);
    accepted(r#"#[hyperfly(via = "u8")] struct S { a: u8 }"#);
}

#[test]
fn enums_need_a_form_the_schema_has() {
    let data = "enum E { A(X), B { x: u8 } }";
    assert!(
        refused(data).contains("externally tagged") || refused(data).contains("needs `#[serde(tag")
    );
    accepted(&format!(r#"#[serde(tag = "kind")] {data}"#));
    accepted(r#"#[serde(untagged)] enum E { A(u8), B { x: u8 } }"#);
    accepted(&format!(r#"#[serde(tag = "t", content = "c")] {data}"#));
    accepted(r#"#[serde(tag = "t", content = "c")] enum E { A(X, Y), B {}, C }"#);
    let message = refused(&format!(r#"#[serde(content = "c")] {data}"#));
    assert!(message.contains("`content`"), "{message}");
    assert!(message.contains("needs `tag`"), "{message}");
    let message = refused(&format!(r#"#[serde(tag = "t", content = "t")] {data}"#));
    assert!(message.contains("two names"), "{message}");
    let message = refused(&format!(r#"#[serde(tag = "t", content = "0")] {data}"#));
    assert!(message.contains("`0`"), "{message}");
    let message = refused(r#"#[serde(tag = "t", content = "c")] enum E { A() }"#);
    assert!(message.contains("unnamed fields"), "{message}");
    let message =
        refused(r#"#[serde(tag = "t", content = "c")] enum E { A(X, #[serde(skip)] Y) }"#);
    assert!(message.contains("`skip`"), "{message}");
    // A name below `content` is not beside the tag.
    accepted(r#"#[serde(tag = "x", content = "c")] enum E { B { x: u8 } }"#);
    let message = refused("#[serde(untagged)] enum E { A(u8), B }");
    assert!(message.contains("null in JSON"), "{message}");
    let message = refused("#[serde(untagged)] enum E { A(u8) }");
    assert!(message.contains("one variant"), "{message}");
    let message = refused(r#"#[serde(tag = "t")] enum E { A(X, Y) }"#);
    assert!(message.contains("several unnamed fields"), "{message}");
    let message = refused(r#"#[serde(tag = "x")] enum E { B { x: u8 } }"#);
    assert!(message.contains("name of the tag"), "{message}");
    let message = refused(r#"#[serde(tag = "t")] enum E { A(X), #[serde(untagged)] B(Y) }"#);
    assert!(message.contains("only some variants"), "{message}");
    assert!(refused("enum E {}").contains("needs a variant"));
}

#[test]
fn the_message_for_the_default_form_says_what_each_remedy_does() {
    let message = refused("enum E { A(X), B { x: u8 } }");
    let at = |part: &str| {
        let found = message.find(part);
        found.unwrap_or_else(|| panic!("no {part}: {message}"))
    };
    let own = at(r#"#[hyperfly(tag = "type", content = "value")]"#);
    let serde = at(r#"#[serde(tag = "type", content = "value")]"#);
    assert!(own < at("leaves its JSON alone") && at("leaves its JSON alone") < serde);
    assert!(serde < at("changes its JSON"));
    accepted(r#"#[hyperfly(tag = "type", content = "value")] enum E { A(X), B { x: u8 } }"#);
}

#[test]
fn a_tag_of_hyperfly_is_the_same_code_as_one_of_serde() {
    for (words, data) in [
        (
            r#"tag = "t", content = "c""#,
            r#"#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
               enum E {
                   #[serde(rename = "first")] A(X),
                   BTwo { x_y: u8, #[serde(rename = "Z")] #[hyperfly(via = "Text")] z: u8, #[serde(flatten)] f: F },
                   C(u8, u8),
                   D,
                   #[serde(skip)] E(Unknown),
               }"#,
        ),
        (
            r#"tag = "t""#,
            r#"#[serde(rename_all = "camelCase", deny_unknown_fields)]
               enum E { A(X), #[serde(rename_all = "kebab-case")] B { x_y: u8 }, C }"#,
        ),
        // Names alone are a `union` as well once a tag is asked for.
        (r#"tag = "t""#, "enum E { A, B }"),
        (r#"tag = "t", content = "c""#, "enum E { A, B }"),
    ] {
        for reads in [true, false] {
            let code = |family: &str| {
                let source = format!("#[{family}({words})] {data}");
                match expand(syn::parse_str(&source).unwrap(), reads) {
                    Ok(code) => code.to_string(),
                    Err(error) => panic!("{error}: {source}"),
                }
            };
            assert_eq!(in_serde_form(&code("hyperfly"), words), code("serde"));
        }
    }
    let borrowed = r#"enum E<'a> { A(&'a str), B { b: &'a [X] } }"#;
    let code = |family: &str| {
        written(&format!(
            r#"#[{family}(tag = "t", content = "c")] {borrowed}"#
        ))
    };
    assert_eq!(
        in_serde_form(&code("hyperfly").unwrap(), "content"),
        code("serde").unwrap()
    );
}

/// The code of an enum with a tag of hyperfly, with the form that the same words of serde give its
/// JSON in the one place that says it.
fn in_serde_form(code: &str, words: &str) -> String {
    let form = match words.contains("content") {
        true => "Form :: Adjacent",
        false => "Form :: Internal",
    };
    assert_eq!(code.matches("Form :: External").count(), 1, "{code}");
    code.replace("Form :: External", form)
}

#[test]
fn a_tag_of_hyperfly_is_for_an_enum_without_one_in_its_json() {
    let data = "enum E { A(X), B { x: u8 } }";
    let refuse = |words: &str, reason: &str| {
        let message = refused(&format!("{words} {data}"));
        assert!(message.contains("on the enum `E`"), "{message}");
        assert!(message.contains(reason), "{message}");
    };
    for serde in [r#"tag = "t""#, r#"tag = "t", content = "c""#] {
        for own in [
            r#"tag = "t""#,
            r#"tag = "u", content = "v""#,
            r#"content = "c""#,
        ] {
            refuse(
                &format!("#[serde({serde})] #[hyperfly({own})]"),
                "without a tag in its JSON",
            );
        }
    }
    refuse(
        r#"#[serde(untagged)] #[hyperfly(tag = "t")]"#,
        "`#[serde(untagged)]`",
    );
    refuse(
        r#"#[serde(untagged)] #[hyperfly(tag = "t", content = "c")]"#,
        "`#[serde(untagged)]`",
    );
    refuse(r#"#[hyperfly(content = "c")]"#, "needs `tag` as well");
    // The names follow the same rules as those of serde.
    let message = refused(&format!(r#"#[hyperfly(tag = "x")] {data}"#));
    assert!(message.contains("name of the tag"), "{message}");
    accepted(&format!(r#"#[hyperfly(tag = "x", content = "c")] {data}"#));
    let message = refused(&format!(r#"#[hyperfly(tag = "c", content = "c")] {data}"#));
    assert!(message.contains("two names"), "{message}");
    let message = refused(&format!(r#"#[hyperfly(tag = "0")] {data}"#));
    assert!(message.contains("`0`"), "{message}");
    let message = refused(r#"#[hyperfly(tag = "t")] enum E { A(X, Y) }"#);
    assert!(message.contains("several unnamed fields"), "{message}");
    let message = refused(
        r#"#[hyperfly(tag = "t", content = "c")] enum E { A(X), #[serde(untagged)] B(Y) }"#,
    );
    assert!(message.contains("only some variants"), "{message}");
}

#[test]
fn an_attribute_without_a_meaning_is_refused_by_name() {
    let on = |attribute: &str, item: &str| {
        let key = attribute
            .trim_start_matches("serde(")
            .trim_start_matches("hyperfly(");
        let key: String = key
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        let message = refused(&item.replace("@", &format!("#[{attribute}]")));
        assert!(message.contains(&format!("`{key}`")), "{message}");
    };
    let data = r#"@ #[serde(tag = "kind")] enum E { A(X), B { x: u8 } }"#;
    for attribute in [
        "serde(untagged)",
        "serde(transparent)",
        "serde(default)",
        r#"serde(default = "path")"#,
        "serde(flatten)",
        "hyperfly(only(x))",
        r#"hyperfly(blank = "path")"#,
        "hyperfly(skip)",
    ] {
        on(attribute, data);
    }
    let message = refused(&data.replace('@', "#[serde(untagged)]"));
    assert!(
        message.contains("`tag` and `untagged` on the enum `E`"),
        "{message}"
    );
    let message = refused(&data.replace('@', "#[serde(default)]"));
    assert!(message.contains("on the enum `E`"), "{message}");
    for attribute in [
        "serde(untagged)",
        r#"serde(rename_all_fields = "camelCase")"#,
        r#"hyperfly(blank = "path")"#,
        "hyperfly(null_if_not_finite)",
    ] {
        on(attribute, "@ struct S { a: u8 }");
    }
    on("serde(default)", "@ struct S(u8);");
    on(
        "hyperfly(only(a))",
        "@ #[serde(transparent)] struct S { a: u8 }",
    );
    for attribute in ["serde(tag = \"t\")", "serde(untagged)", "hyperfly(only(a))"] {
        on(attribute, "struct S { @ a: u8 }");
        on(attribute, "struct S(@ u8);");
    }
    for attribute in [r#"hyperfly(tag = "t")"#, r#"hyperfly(content = "c")"#] {
        on(attribute, "@ struct S { a: u8 }");
        on(attribute, "@ struct S(u8);");
        on(attribute, "struct S { @ a: u8 }");
        on(attribute, "struct S(@ u8);");
        on(attribute, r#"#[serde(tag = "kind")] enum E { @ A(X), B }"#);
        // The other type has the form.
        on(attribute, r#"@ #[hyperfly(via = "X")] enum E { A(X) }"#);
    }
    let variant = r#"#[serde(tag = "kind")] enum E { @ A(X), B }"#;
    for attribute in ["serde(default)", "hyperfly(only(x))", "hyperfly(skip)"] {
        on(attribute, variant);
    }
    // A type that travels as another one keeps the form it has in JSON to itself.
    accepted(r#"#[serde(tag = "t", from = "X", into = "X")] enum E { A(X) }"#);
    accepted(r#"#[serde(default)] #[hyperfly(via = "X", blank = "path")] struct S { a: u8 }"#);
}

#[test]
fn a_name_belongs_to_a_type() {
    for source in [
        "struct S { a: u8 }",
        "struct S(u8);",
        "enum E { A }",
        r#"#[serde(tag = "t")] enum E { A { a: u8 } }"#,
        r#"#[hyperfly(via = "X")] struct S { a: u8 }"#,
    ] {
        accepted(&format!(r#"#[hyperfly(name = "Name")] {source}"#));
    }
    for source in [
        r#"struct S { #[hyperfly(name = "Name")] a: u8 }"#,
        r#"enum E { #[hyperfly(name = "Name")] A }"#,
    ] {
        let message = refused(source);
        assert!(message.contains("`name`"), "{message}");
    }
    let message = refused(r#"#[hyperfly(name = "")] struct S { a: u8 }"#);
    assert!(message.contains("needs a name"), "{message}");
}

#[test]
fn every_refused_attribute_of_a_field_counts() {
    // The conversion answers `with`, and nothing answers the other one.
    let message = refused(&field(
        r#"#[serde(with = "path", skip_serializing)] #[hyperfly(via = "Text")]"#,
    ));
    assert!(message.contains("`skip_serializing`"), "{message}");
    let message = refused(&field(
        r#"#[serde(serialize_with = "path", alias = "w")] #[hyperfly(via = "Text")]"#,
    ));
    assert!(message.contains("`alias`"), "{message}");
}

#[test]
fn the_field_of_a_newtype_is_looked_at() {
    let variant =
        |attribute: &str| format!(r#"#[serde(tag = "kind")] enum E {{ A(#[{attribute}] X), B }}"#);
    let newtype = |attribute: &str| format!("struct S(#[{attribute}] u8);");
    for attribute in [
        r#"serde(with = "m")"#,
        r#"serde(deserialize_with = "m")"#,
        "serde(skip)",
        "serde(default)",
        r#"serde(rename = "x")"#,
        r#"serde(skip_serializing_if = "p")"#,
        "serde(flatten)",
        r#"hyperfly(via = "Text")"#,
        "hyperfly(skip)",
        "hyperfly(null_if_not_finite)",
        "hyperfly(required)",
        "hyperfly(keep_null)",
        r#"hyperfly(blank = "p")"#,
    ] {
        let key: String = attribute
            .split('(')
            .nth(1)
            .unwrap()
            .chars()
            .take_while(|letter| letter.is_alphanumeric() || *letter == '_')
            .collect();
        let message = refused(&variant(attribute));
        assert!(message.contains(&format!("`{key}`")), "{message}");
        assert!(message.contains("variant `A`"), "{message}");
        let message = refused(&newtype(attribute));
        assert!(!message.is_empty(), "{message}");
    }
    accepted(&variant(r#"serde(with = "m")] #[hyperfly(ignore_serde)"#));
    accepted(&newtype(r#"serde(with = "m")] #[hyperfly(ignore_serde)"#));
}

#[test]
fn a_struct_of_several_unnamed_fields_is_a_list_whatever_is_skipped() {
    let refuse = |source: &str| {
        let message = refused(source);
        assert!(message.contains("list"), "{message}");
    };
    refuse("struct S(u8, #[serde(skip)] PhantomData<u8>);");
    refuse("struct S(u8, #[hyperfly(skip)] u8);");
    accepted("#[serde(transparent)] struct S(u8, #[serde(skip)] PhantomData<u8>);");
    // serde looks past this one without being told.
    accepted("#[serde(transparent)] struct S(u8, std::marker::PhantomData<u8>);");
    accepted("#[serde(transparent)] struct S { a: u8, b: PhantomData<u8> }");
}

#[test]
fn structs_need_named_fields() {
    assert!(refused("struct S;").contains("without fields"));
    assert!(refused("struct S(u8, u8);").contains("several unnamed fields"));
    assert!(refused("struct S<'a> { a: &'a str }").contains("cannot borrow"));
    assert!(refused("union U { a: u8 }").contains("union"));
    accepted("struct S(u8);");
}

/// The result of `#[derive(Encode)]`: the code, or the message.
fn written(source: &str) -> Result<String, String> {
    match expand(syn::parse_str(source).unwrap(), false) {
        Ok(code) => Ok(code.to_string()),
        Err(error) => Err(error.to_string()),
    }
}

#[test]
fn a_type_that_is_only_written_has_no_code_that_reads() {
    for source in [
        "struct S<'a> { a: &'a str }",
        "struct S<'a>(&'a str);",
        r#"#[serde(tag = "kind")] enum E<'a> { A { a: &'a str }, B(X<'a>), C }"#,
        r#"#[serde(tag = "kind", content = "value")] enum E<'a> { A { a: &'a str }, B(u8, u8), C }"#,
        r#"#[serde(untagged)] enum E<'a> { A { a: &'a str }, B(u8) }"#,
        "enum E { A, B }",
        r#"#[serde(into = "u8")] struct S { a: u8 }"#,
        r#"#[hyperfly(via = "u8")] struct S { a: u8 }"#,
    ] {
        let code = written(source).unwrap();
        for name in ["Reader", "Typed", "blank", "BLANK_DEPTH"] {
            assert!(!code.contains(name), "`{name}` for {source}: {code}");
        }
    }
    let message = refused("struct S<'a> { a: &'a str }");
    assert!(message.contains("derive `Encode`"), "{message}");
}

#[test]
fn only_attributes_for_reading_are_waved_through() {
    for attribute in [
        r#"deserialize_with = "path""#,
        r#"alias = "w""#,
        "borrow",
        "skip_deserializing",
        "skip_serializing",
        r#"rename(serialize = "a", deserialize = "b")"#,
    ] {
        written(&field(&format!("#[serde({attribute})]"))).unwrap();
    }
    for (attribute, key) in [
        (r#"with = "path""#, "with"),
        (r#"serialize_with = "path""#, "serialize_with"),
        (r#"getter = "path""#, "getter"),
        (r#"brand_new(a = "b")"#, "brand_new"),
    ] {
        let message = written(&field(&format!("#[serde({attribute})]"))).unwrap_err();
        assert!(message.contains(&format!("`{key}`")), "{message}");
    }
    let message = written(&field(r#"#[hyperfly(blank = "path")]"#)).unwrap_err();
    assert!(message.contains("only written"), "{message}");
}

#[test]
fn a_field_that_is_not_written_is_left_out_or_refused() {
    // serde writes such a variant without its data, or the list without the element.
    let skipped = "#[serde(skip_serializing)]";
    for source in [
        format!(r#"#[serde(tag = "kind")] enum E {{ A({skipped} X), B }}"#),
        format!(r#"#[serde(tag = "kind", content = "c")] enum E {{ A({skipped} X), B }}"#),
        format!(r#"#[serde(tag = "kind", content = "c")] enum E {{ A(u8, {skipped} u8), B }}"#),
        format!("#[serde(untagged)] enum E {{ A({skipped} X), B(u8) }}"),
    ] {
        let message = written(&source).unwrap_err();
        assert!(message.contains("`skip_serializing`"), "{message}");
        assert!(message.contains("variant `A`"), "{message}");
    }
    let message = written(&format!("struct S({skipped} u8);")).unwrap_err();
    assert!(message.contains("no field to send"), "{message}");
    for source in [
        format!("struct S {{ a: u8, {skipped} b: Unknown }}"),
        format!("#[serde(transparent)] struct S(u8, {skipped} Unknown);"),
        format!(r#"#[serde(tag = "kind")] enum E {{ A {{ a: u8, {skipped} b: Unknown }}, B }}"#),
        format!(r#"#[serde(tag = "kind")] enum E {{ {skipped} A(Unknown), B }}"#),
    ] {
        let code = written(&source).unwrap();
        assert!(!code.contains("Unknown"), "{code}");
        // Told that the attribute does not matter, the field travels, as it does for `Typed`.
        let sent = source.replace(skipped, &format!("{skipped} #[hyperfly(ignore_serde)]"));
        if !source.contains("transparent") {
            let code = written(&sent).unwrap();
            assert!(code.contains("Unknown"), "{code}");
        }
    }
    // What serde has for reading does nothing in these places either.
    for attribute in [
        r#"deserialize_with = "path""#,
        r#"alias = "w""#,
        "borrow",
        "skip_deserializing",
    ] {
        for source in [
            r#"#[serde(tag = "kind")] enum E { A(@ X), B }"#,
            "struct S(@ X);",
        ] {
            let code = |attribute: &str| written(&source.replace('@', attribute)).unwrap();
            assert_eq!(code(&format!("#[serde({attribute})]")), code(""));
        }
    }
}

#[test]
fn flattened_structs_travel_field_by_field() {
    let flat =
        |attributes: &str| format!("struct S {{ #[serde(flatten)] {attributes} inner: Inner }}");
    accepted(&flat(""));
    accepted(&flat("#[serde(default)]"));
    accepted(&flat("#[hyperfly(skip)]"));
    let message = refused(&flat(r#"#[serde(skip_serializing_if = "path")]"#));
    assert!(message.contains("`inner`"), "{message}");
    let message = refused("struct S<T> { #[serde(flatten)] inner: Inner, t: T }");
    assert!(
        message.contains("without parameters such as `T`"),
        "{message}"
    );
}

#[test]
fn the_list_of_travelling_fields_names_fields() {
    accepted("#[hyperfly(only(a))] struct S { a: u8, b: Unknown }");
    let message = refused("#[hyperfly(only(a, c))] struct S { a: u8, b: Unknown }");
    assert!(message.contains("no field of this name"), "{message}");
    let message = refused(r#"struct S { #[hyperfly(onyl)] a: u8 }"#);
    assert!(message.contains("expected `skip`"), "{message}");
    let both = r#"#[hyperfly(null_if_not_finite, via = "Text")]"#;
    assert!(refused(&field(both)).contains("null_if_not_finite"));
}
