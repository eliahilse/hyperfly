"""Load a codec from discovery text and its expected fingerprint."""

from __future__ import annotations

import json
import re
from typing import Any, Literal, NoReturn

from ._codec import WIRE_VERSION, Codec, PackHooks, compile_ir
from ._ir import _PLAN_VERSION, _fail, _is_safe_int
from ._wire import FingerprintMismatchError, HyperflyError, Limits


def _invalid_constant(token: str) -> NoReturn:
    raise ValueError(f"invalid JSON constant {token}")


def _parse(text: str) -> Any:
    # Integers in the wire domain are exact in binary64. Parsing as float
    # avoids the interpreter's digit limit on out-of-domain integer tokens.
    decoder = json.JSONDecoder(parse_int=float, parse_constant=_invalid_constant)
    try:
        return decoder.decode(text)
    except RecursionError:
        # A caller deep in the stack can exhaust the JSON parser even within
        # the artifact nesting bound. Parse containers on an explicit stack
        # and leave strings, escapes and numbers to the standard decoder.
        return _parse_containers(text, decoder)


def _parse_containers(text: str, decoder: json.JSONDecoder) -> Any:
    pos = 0

    def peek() -> str:
        nonlocal pos
        while pos < len(text) and text[pos] in " \t\r\n":
            pos += 1
        return text[pos:pos + 1]

    def value() -> Any:
        nonlocal pos
        token = peek()
        if token in ("[", "{"):
            pos += 1
            container: Any = [] if token == "[" else {}
            stack.append(container)
            return container
        item, pos = decoder.raw_decode(text, pos)
        return item

    stack: list[Any] = []
    root = value()
    while stack:
        parent = stack[-1]
        token = peek()
        if token == ("]" if isinstance(parent, list) else "}"):
            pos += 1
            stack.pop()
            continue
        if parent:
            if token != ",":
                raise ValueError("expected comma")
            pos += 1
        if isinstance(parent, list):
            parent.append(value())
        else:
            if peek() != '"':
                raise ValueError("expected object key")
            key, pos = decoder.raw_decode(text, pos)
            if peek() != ":":
                raise ValueError("expected colon")
            pos += 1
            parent[key] = value()
    if peek():
        raise ValueError("trailing data")
    return root


def load_artifact(
    text: str | bytes, fingerprint: str, *, limits: Limits | None = None,
    pack: PackHooks | Literal[False] | None = None,
) -> Codec[Any]:
    """Compile discovery JSON and verify its canonical fingerprint (negotiation §3).

    Raise code ``artifact`` for malformed text, ``ir`` for invalid content and
    ``fingerprint`` for a malformed or mismatched fingerprint.
    """
    if not isinstance(fingerprint, str) or not re.fullmatch("[0-9a-fA-F]{32}", fingerprint):
        raise HyperflyError("fingerprint", "expected 32 hex characters")
    if not isinstance(text, (bytes, str)):
        raise HyperflyError("artifact", "expected artifact text or UTF-8 bytes")
    try:
        root = _parse(text.decode("utf-8") if isinstance(text, bytes) else text)
    except ValueError as error:
        raise HyperflyError("artifact", "artifact is not UTF-8 JSON") from error
    if not isinstance(root, dict) or root.keys() - {"wire", "plan", "ir", "profile"}:
        _fail("$", "expected a codec artifact")
    if not _is_safe_int(root.get("wire")) or root["wire"] != WIRE_VERSION:
        _fail("$.wire", "unsupported wire version")
    plan = root.get("plan")
    if not isinstance(plan, dict) or plan.keys() != {"layout", "version"}:
        _fail("$.plan", "expected layout and version")
    layout = plan["layout"]
    if not isinstance(layout, str) or layout not in _PLAN_VERSION:
        _fail("$.plan.layout", "unsupported layout")
    if not _is_safe_int(plan["version"]) or plan["version"] != _PLAN_VERSION[layout]:
        _fail("$.plan.version", "unsupported plan version")
    profile = None
    if "profile" in root:
        shared = root["profile"]
        columns = shared.get("columns") if isinstance(shared, dict) else None
        extended = isinstance(columns, list) and any(
            isinstance(c, dict) and ("grammar" in c or "derived" in c) for c in columns
        )
        profile = {"version": 2 if extended else 1, "shared": shared}
    codec = compile_ir(root.get("ir"), plan=layout, limits=limits, pack=pack, profile=profile)
    if codec.fingerprint != fingerprint.lower():
        raise FingerprintMismatchError(fingerprint.lower(), codec.fingerprint)
    return codec
