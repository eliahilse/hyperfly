---
"hyperfly": minor
---

Write lists of numbers straight from typed arrays with the `pooled` plan, and read lists of `float64` as a `Float64Array` with the new `float64Arrays` option of `pooledReader`. Long plain lists of `float64` also take about half the time.
