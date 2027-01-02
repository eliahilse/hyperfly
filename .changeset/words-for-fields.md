---
"@hyperfly/rust": minor
---

The feature `json` has three new words for fields: `#[json(or_missing)]` counts a value that does not fit as not there, `#[json(keep_null)]` tells null from a missing field, and `#[json(required)]` refuses a missing `Option`. They replace the functions that serde needs for the same.
