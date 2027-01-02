---
"@hyperfly/rust": minor
---

The feature `json` reads and writes JSON text straight from Rust types, without serde. `#[derive(ReadJson, WriteJson)]` takes the `#[serde(...)]` attributes a type has, `json::from_str` and `json::to_string` give what `serde_json` gives for it, and an error names the path, the line and the column.
