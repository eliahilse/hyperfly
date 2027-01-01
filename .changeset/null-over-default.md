---
"@hyperfly/rust": patch
---

Fix null values that arrived as the default in `Typed` fields with `#[serde(default)]` whose type wraps an `Option` and has another `Default`. Where `skip_serializing_if` leaves the schema no null, encoding one is now an error.
