---
"@hyperfly/rust": minor
---

Turn a `hyperfly_core::Value` or a `serde_json::Value` into your own types with `typed::from_value`, and back with `typed::to_value`, using the serde attributes they already have. Errors name the place, such as `$.blocks[3].width`, and neither serde nor the schema is needed.
