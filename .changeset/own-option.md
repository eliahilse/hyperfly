---
"@hyperfly/rust": patch
---

Fix null values that arrived as the default in `Typed` fields with `#[serde(default)]` when the type is one of your own that is called `Option`. In a transparent struct, a type of your own that is called `PhantomData` no longer compiles instead of being left out.
