---
"hyperfly": minor
---

Write lists of numbers straight from typed arrays with the `pooled` plan, and read them back as typed arrays with the new `float64Arrays` and `intArrays` options of `pooledReader`. Plain lists of `float64` with 100 numbers or more are also written and read about 1.5 times faster or better.
