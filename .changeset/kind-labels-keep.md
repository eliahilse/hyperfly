---
"@hyperfly/rust": minor
---

Send an enum whose serde JSON has to stay `{"text": ...}` with `#[hyperfly(tag = "type", content = "value")]`. Peers read a tagged union, and stored JSON does not change.
