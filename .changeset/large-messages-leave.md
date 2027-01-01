---
"hyperfly": patch
---

Encoders of the `pooled` plan, `pooledWriter` included, no longer hold on to up to twice the size of the largest message they have written. Buffers above 4 MB are released after each message.
