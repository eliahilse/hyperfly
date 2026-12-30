---
"hyperfly": patch
---

Encode the bytes a `Uint8Array` subclass really holds and report detached buffers with coded errors. Decoded bytes are always independent `Uint8Array` copies, including when the input is a Node `Buffer`.
