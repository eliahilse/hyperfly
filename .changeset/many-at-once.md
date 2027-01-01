---
"@hyperfly/rust": patch
---

Reading and writing with `TypedCodec` is faster, and several times as fast for long lists of numbers and for text that is not ASCII. WebAssembly builds that turn `simd128` on gain most with such text.
