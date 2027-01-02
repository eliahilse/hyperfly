//! What does not compile, and what it says.

use super::attr::Way;
use super::model::Model;

fn says(text: &str) -> String {
    let way = |way, make: fn(&Model) -> syn::Result<proc_macro2::TokenStream>| {
        let input = syn::parse_str(text).unwrap();
        let made = Model::read(input, way).and_then(|model| make(&model));
        made.map_or_else(|wrong| wrong.to_string(), |_| String::new())
    };
    let write = way(Way::Write, super::write::derive);
    let read = way(Way::Read, super::read::derive);
    if write.is_empty() {
        read
    } else {
        write
    }
}

#[test]
fn forms_that_are_not_known_stop_the_build() {
    let unknown = "this attribute is not known here";
    for (text, words) in [
        ("#[serde(bound = \"\")] struct S { x: u8 }", unknown),
        ("#[serde(expecting = \"a\")] struct S { x: u8 }", unknown),
        (
            "#[serde(variant_identifier)] enum E { A }",
            "`variant_identifier` is only read",
        ),
        ("struct S<'a> { #[serde(borrow)] x: &'a str }", unknown),
        ("struct S { #[serde(getter = \"x\")] x: u8 }", unknown),
        ("struct S { #[serde(a::b)] x: u8 }", unknown),
        (
            "#[serde(untagged)] enum E { #[serde(untagged)] A }",
            unknown,
        ),
        ("enum E { #[serde(with = \"m\")] A(u8) }", unknown),
        (
            "#[serde(rename_all = \"camel\")] struct S { x: u8 }",
            "no rename rule of this name",
        ),
        (
            "struct S { #[serde(rename = \"a\\\"b\")] x: u8 }",
            "names with escapes are not known here",
        ),
        (
            "struct S { #[serde(rename = \"a\", rename = \"b\")] x: u8 }",
            "`rename`: said twice",
        ),
        (
            "struct S { #[serde(rename(other = \"a\"))] x: u8 }",
            "a name goes by",
        ),
        (
            "struct S { #[serde(skip = \"a\")] x: u8 }",
            "`skip`: stands alone",
        ),
        (
            "struct S { x: u8, #[serde(rename = \"x\")] y: u8 }",
            "another field reads under this name",
        ),
        (
            "struct S { x: u8, #[serde(alias = \"x\")] y: u8 }",
            "another field reads under this name",
        ),
        (
            "enum E { A, #[serde(alias = \"A\")] B }",
            "another variant reads under this name",
        ),
        (
            "#[serde(tag = \"x\")] enum E { A { x: u8 } }",
            "the tag has this name already",
        ),
        (
            "#[serde(tag = \"x\")] enum E { A(u8, u8) }",
            "a list has no place for the tag",
        ),
        (
            "#[serde(tag = \"x\")] struct S { y: u8 }",
            "`tag`, `content` and `untagged` are for enums",
        ),
        ("#[serde(content = \"x\")] enum E { A }", "do not fit"),
        (
            "#[serde(tag = \"x\", content = \"x\")] enum E { A(u8) }",
            "the tag has this name already",
        ),
        ("#[serde(tag = \"x\", untagged)] enum E { A }", "do not fit"),
        ("#[serde(default)] enum E { A }", "are for structs"),
        (
            "#[serde(transparent)] struct S { x: u8, y: u8 }",
            "`transparent` needs one field",
        ),
        (
            "struct S(#[serde(skip)] u8);",
            "the only value cannot be skipped",
        ),
        (
            "struct S(u8, #[serde(skip_serializing_if = \"f\")] u8);",
            "a field without a name has none",
        ),
        (
            "struct S(#[serde(rename = \"a\")] u8, u8);",
            "a field without a name has none",
        ),
        (
            "struct S { #[serde(flatten, alias = \"a\")] x: T }",
            "a flattened field has no name",
        ),
        (
            "struct S { #[json(with = \"m\")] #[serde(flatten)] x: T }",
            "a function reads and writes whole values",
        ),
        (
            "#[serde(tag = \"t\")] enum E { A(#[json(deserialize_with = \"f\")] T) }",
            "a function reads and writes whole values",
        ),
        (
            "#[serde(tag = \"t\")] enum E { A(#[json(serialize_with = \"f\")] T) }",
            "a function reads and writes whole values",
        ),
        (
            "enum E { #[serde(skip_serializing)] A }",
            "leaves out a variant",
        ),
        (
            "enum E { #[serde(other)] A(u8) }",
            "`other` is for variants without a value",
        ),
        (
            "enum E { #[serde(other)] A, #[serde(other)] B }",
            "one variant is `other` already",
        ),
        ("union U { x: u8 }", "a union has no JSON"),
    ] {
        let said = says(text);
        assert!(said.contains(words), "{text}: {said:?}");
    }
}

#[test]
fn words_of_our_own_stand_where_they_mean_something() {
    for (text, words) in [
        (
            "struct S { #[serde(or_missing)] x: Option<u8> }",
            "not known here",
        ),
        (
            "struct S { #[json(or_missing)] x: u8 }",
            "needs an `Option` or a `default`",
        ),
        (
            "struct S { #[json(keep_null)] x: u8 }",
            "are for an `Option`",
        ),
        (
            "struct S { #[json(required)] x: Vec<Option<u8>> }",
            "are for an `Option`",
        ),
        (
            "struct S { #[json(or_missing, required)] x: Option<u8> }",
            "count as missing",
        ),
        (
            "struct S { #[json(keep_null, required)] x: Option<u8> }",
            "tell null from",
        ),
        (
            "struct S { #[json(default, required)] x: Option<u8> }",
            "there is a default",
        ),
        (
            "#[serde(default)] struct S { #[json(required)] x: Option<u8> }",
            "there is a default",
        ),
        (
            "struct S { #[serde(skip_serializing_if = \"f\")] #[json(required)] x: Option<u8> }",
            "leaves it out",
        ),
        (
            "struct S { #[json(or_missing, deserialize_with = \"f\")] x: Option<u8> }",
            "so no function can",
        ),
        (
            "struct S { #[json(or_missing, with = \"m\")] x: Option<u8> }",
            "so no function can",
        ),
        (
            "struct S { #[json(or_missing, skip)] x: Option<u8> }",
            "a field that is read",
        ),
        (
            "struct S { #[serde(flatten)] #[json(or_missing)] x: Option<T> }",
            "under its own name",
        ),
        (
            "struct S(#[json(or_missing)] Option<u8>);",
            "under its own name",
        ),
        (
            "struct S { #[json(or_missing = true)] x: Option<u8> }",
            "stands alone",
        ),
    ] {
        let said = says(text);
        assert!(said.contains(words), "{text}: {said:?}");
    }
    for text in [
        "struct S { #[json(or_missing)] x: Option<u8> }",
        "struct S { #[json(or_missing, default)] x: u8 }",
        "#[serde(default)] struct S { #[json(or_missing)] x: u8 }",
        "struct S { #[json(or_missing, keep_null)] x: std::option::Option<Option<u8>> }",
        // serde's function for the same may stay, and one for writing counts
        "struct S { #[serde(deserialize_with = \"f\")] #[json(required)] x: Option<u8> }",
        "struct S { #[serde(with = \"m\")] #[json(or_missing, serialize_with = \"f\")] x: Option<u8> }",
        "enum E { V { #[json(or_missing)] x: Option<u8> } }",
    ] {
        assert_eq!(says(text), "", "{text}");
    }
}

#[test]
fn forms_that_are_known_go_through() {
    for text in [
        "struct S { #[serde(rename(serialize = \"a\", deserialize = \"b\"))] x: u8 }",
        "#[serde(tag = \"x\", content = \"y\")] enum E { A { x: u8 } }",
        "#[serde(tag = \"x\")] enum E { A { #[serde(skip)] x: u8 } }",
        "#[serde(rename(serialize = \"a\"), rename_all(deserialize = \"lowercase\"))] struct S { x: u8 }",
        "#[serde(default)] struct S<T> { x: T, #[serde(skip)] y: PhantomData<T> }",
        "struct S { #[serde(with = \"m\")] #[json(deserialize_with = \"f\")] x: u8 }",
        "/// said\n#[repr(C)] struct S { #[cfg(test)] x: u8 }",
    ] {
        assert_eq!(says(text), "", "{text}");
    }
}
