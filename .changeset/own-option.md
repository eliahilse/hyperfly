---
"@hyperfly/rust": patch
---

Fix null values that arrived as the default in `Typed` fields with `#[serde(default)]` when a type of your own is called `Option`. One called `PhantomData` in a transparent struct is now a build error, no longer left out.
