---
"hyperfly": minor
---

Write lists of numbers straight from typed arrays with the `pooled` plan, and read them back as typed arrays with the new `float64Arrays` and `intArrays` options of `pooledReader`. Long plain lists of `float64` also take about half the time.
