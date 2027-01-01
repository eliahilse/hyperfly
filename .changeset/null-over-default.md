---
"@hyperfly/rust": patch
---

Fix null values that arrived as the default in `Typed` fields with `#[serde(default)]`, when the type can be null but is not written as an `Option` and its `Default` is another value. With `skip_serializing_if`, where the schema has no null for such a field, encoding it is now an error.
