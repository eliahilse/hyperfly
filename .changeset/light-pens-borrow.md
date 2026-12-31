---
"@hyperfly/rust": minor
---

Derive `Encode` for types that are only written. They may borrow what they hold, such as `&str` and slices, and add no code that reads.
