---
"@hyperfly/rust": patch
---

Fix `typed::from_value` never returning for some values, when an untagged enum tries one variant after another in a document with nine or more strings. Messages are not affected.
