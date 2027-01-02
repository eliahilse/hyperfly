---
"hyperfly": patch
---

A string you keep from a message read with the `pooled` plan no longer keeps the text of the whole message in memory, only the 32 KB around it.
