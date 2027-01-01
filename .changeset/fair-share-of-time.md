---
"@hyperfly/rust": patch
---

Writing with `TypedCodec` and reading with `typed::from_value` now take time in proportion to the value, whatever strings it holds and however many untagged enums try a second variant. Some values took minutes before.
