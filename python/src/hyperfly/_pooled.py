"""Pooled v1. A plan holds schema lookups, each body owns its string pool."""

from __future__ import annotations

import math
import struct
from typing import Any

from ._codec import (
    _canon_float, _check_int, _decode_int_value, _dfail, _efail, _int_form,
    _literal_matches, _utf8,
)
from ._ir import _is_safe_int, admits_null, resolve, variant_class
from ._wire import (
    Budget, DecodeError, EncodeError, Limits, Reader, read_bitmap, read_uleb,
    write_bitmap, write_uleb, zigzag,
)

_Node = dict[str, Any]
_MISSING = object()


def _value_class(value: Any) -> str | None:
    if type(value) is bool:
        return "boolean"
    if type(value) in (int, float):
        return "number"
    if type(value) is str:
        return "string"
    if isinstance(value, (bytes, bytearray)):
        return "bytes"
    if type(value) is list:
        return "array"
    if isinstance(value, dict):
        return "object"
    return None


class PooledPlan:
    def __init__(self, ir: _Node, limits: Limits) -> None:
        self.limits = limits
        self.defs = {e["name"]: e["type"] for e in ir.get("defs", ())}
        self.root = self.resolve(ir.get("root", ir))
        self.choices: dict[int, dict[str, int]] = {}
        # Index each declaration once, without traversing recursive edges.
        stack = [self.root, *self.defs.values()]
        while stack:
            node = stack.pop()
            kind = node["kind"]
            if kind == "union":
                self.choices[id(node)] = {e["name"]: i for i, e in enumerate(node["variants"])}
                stack.extend(e["type"] for e in node["variants"])
            elif kind == "oneOf":
                choices: dict[str, int] = {}
                for i, variant in enumerate(node["variants"]):
                    cls = variant_class(self.resolve(variant))
                    assert cls is not None
                    choices[cls] = i
                self.choices[id(node)] = choices
                stack.extend(node["variants"])
            elif kind == "struct":
                stack.extend(f["type"] for f in node["fields"])
            elif kind == "map":
                stack.append(node["value"])
            elif kind == "nullable":
                stack.append(node["inner"])
            elif kind == "array":
                stack.append(node["element"])

    def resolve(self, node: _Node) -> _Node:
        return resolve(node, self.defs)

    def one_of(self, node: _Node, value: Any, *, json: bool = False) -> int | None:
        cls = _value_class(value)
        choices = self.choices[id(node)]
        if json and cls == "string" and "bytes" in choices:
            return choices["bytes"]
        return choices.get(cls) if cls else None

    def encode(self, value: Any) -> bytes:
        writer = _Writer(self)
        writer.write(self.root, value, "$", 0)
        size = len(writer.block)
        if size >= 1 << 32:
            _efail("limit", "$", "string block too long")
        writer.out.extend(writer.block)
        writer.out.extend(size.to_bytes(4, "little"))
        if writer.budget.bytes > self.limits.byte_budget(len(writer.out)):
            _efail("limit", "$", "decoded bytes exceed the final byte budget")
        return bytes(writer.out)

    def decode(self, data: bytes) -> Any:
        reader = _Reader(self, data)
        value = reader.read(self.root, "$", 0)
        reader.expect_end()
        if reader.offset != len(reader.block):
            _dfail("trailing", "$", "unused text in string block")
        return value


class _Writer:
    def __init__(self, plan: PooledPlan) -> None:
        self.plan = plan
        self.limits = plan.limits
        self.budget = Budget(self.limits.max_total_items, self.limits.max_total_bytes)
        self.out = bytearray()
        self.block = bytearray()
        self.strings: dict[str, tuple[int, int]] = {}

    def string(self, value: Any, path: str) -> None:
        if type(value) is not str:
            _efail("type", path, "expected string")
        previous = self.strings.get(value)
        if previous is not None:
            index, size = previous
            self.budget.charge_bytes(size, path, EncodeError)
            write_uleb(self.out, 2 * index + 1)
            return
        data = _utf8(value, path)
        size = len(data)
        if size > self.limits.max_byte_length:
            _efail("limit", path, "string length exceeds limit")
        self.budget.charge_bytes(size, path, EncodeError)
        self.strings[value] = len(self.strings), size
        units = len(value) if value.isascii() else len(value.encode("utf-16-le")) // 2
        write_uleb(self.out, 2 * units)
        self.block.extend(data)

    def write(self, node: _Node, value: Any, path: str, depth: int) -> None:
        if depth > self.limits.max_depth:
            _efail("depth", path, "nesting exceeds limit")
        out = self.out
        node = self.plan.resolve(node)
        if node["kind"] == "oneOf":
            index = self.plan.one_of(node, value)
            if index is None:
                _efail("type", path, "no matching oneOf variant")
            write_uleb(out, index)
            node = self.plan.resolve(node["variants"][index])
        if node["kind"] == "union":
            if not isinstance(value, dict):
                _efail("type", path, "expected object")
            tag = value.get(node["tag"], _MISSING)
            if tag is _MISSING:
                _efail("required", path, "missing union tag")
            if type(tag) is not str or tag not in self.plan.choices[id(node)]:
                _efail("type", path, "unknown union tag")
            index = self.plan.choices[id(node)][tag]
            write_uleb(out, index)
            node = self.plan.resolve(node["variants"][index]["type"])

        kind = node["kind"]
        if kind == "json":
            if value is None:
                out.append(0)
            elif type(value) is bool:
                out.append(2 if value else 1)
            elif _is_safe_int(value):
                out.append(3)
                write_uleb(out, zigzag(int(value)))
            elif type(value) is float:
                out.append(4)
                out.extend(struct.pack("<d", _canon_float(value, path)))
            elif type(value) is str:
                out.append(5)
                self.string(value, path)
            elif type(value) is list:
                out.append(6)
                kind = "array"
            elif isinstance(value, dict):
                out.append(7)
                kind = "map"
            else:
                _efail("type", path, "expected JSON value")
            if kind == "json":
                return

        if kind == "array":
            if type(value) is not list:
                _efail("type", path, "expected array")
            count = len(value)
            if count > self.limits.max_items:
                _efail("limit", path, "array count exceeds limit")
            if "length" not in node:
                write_uleb(out, count)
            elif count != node["length"]:
                _efail("type", path, "wrong fixed array length")
            self.budget.charge(count, path, EncodeError)
            element = node.get("element", node)
            for i, item in enumerate(value):
                self.write(element, item, f"{path}[{i}]", depth + 1)
        elif kind == "map":
            if not isinstance(value, dict):
                _efail("type", path, "expected object")
            count = len(value)
            if count > self.limits.max_items:
                _efail("limit", path, "map count exceeds limit")
            self.budget.charge(count, path, EncodeError)
            write_uleb(out, count)
            child = node.get("value", node)
            seen: set[str] = set()
            for i, (key, item) in enumerate(value.items()):
                self.string(key, path)
                if key in seen:
                    _efail("duplicate", path, "duplicate key")
                seen.add(key)
                self.write(child, item, f"{path}[{i}]", depth + 1)
        elif kind == "struct":
            if not isinstance(value, dict):
                _efail("type", path, "expected object")
            presence: list[bool] = []
            nulls: list[bool] = []
            fields = []
            for field in node["fields"]:
                name = field["name"]
                item = value.get(name, _MISSING)
                if field.get("optional"):
                    presence.append(item is not _MISSING)
                elif item is _MISSING:
                    _efail("required", f"{path}.{name}", "required field missing")
                if field.get("nullable"):
                    nulls.append(item is None)
                    if item is None:
                        continue
                elif item is None and not admits_null(self.plan.resolve(field["type"])):
                    _efail("type", f"{path}.{name}", "null for non-nullable field")
                if item is not _MISSING:
                    fields.append((field, item))
            write_bitmap(out, presence)
            write_bitmap(out, nulls)
            for field, item in fields:
                self.write(field["type"], item, f"{path}.{field['name']}", depth + 1)
        elif kind == "nullable":
            out.append(int(value is not None))
            if value is not None:
                self.write(node["inner"], value, path, depth + 1)
        elif kind == "string":
            self.string(value, path)
        elif kind == "bytes":
            if not isinstance(value, (bytes, bytearray)):
                _efail("type", path, "expected bytes")
            if len(value) > self.limits.max_byte_length:
                _efail("limit", path, "bytes length exceeds limit")
            self.budget.charge_bytes(len(value), path, EncodeError)
            write_uleb(out, len(value))
            out.extend(value)
        elif kind == "bool":
            if type(value) is not bool:
                _efail("type", path, "expected boolean")
            out.append(int(value))
        elif kind == "int":
            write_uleb(out, _int_form(node, _check_int(node, value, path)))
        elif kind == "float64":
            out.extend(struct.pack("<d", _canon_float(value, path)))
        elif kind == "literal":
            if not _literal_matches(node["value"], value):
                _efail("type", path, "literal mismatch")
        elif kind == "enum":
            member = value if type(value) is str else getattr(value, "value", value)
            if type(member) is not str or member not in node["members"]:
                _efail("type", path, "unknown enum member")
            write_uleb(out, node["members"].index(member))


class _Reader(Reader):
    def __init__(self, plan: PooledPlan, data: bytes) -> None:
        size = int.from_bytes(data[-4:], "little")
        end = len(data) - size - 4
        if end < 0:
            _dfail("truncated", "$", "missing string block or footer")
        try:
            self.block = data[end:-4].decode("utf-8")
        except UnicodeDecodeError:
            _dfail("utf8", "$", "invalid string block")
        # Only the value bytes pay the one-byte floor. The byte budget uses
        # the entire body, including text and footer.
        super().__init__(data[:end], plan.limits)
        self.budget = Budget(self.limits.max_total_items, self.limits.byte_budget(len(data)))
        self.plan = plan
        self.offset = 0
        self.strings: list[tuple[str, int]] = []

    def string(self, path: str) -> str:
        ref = read_uleb(self)
        n = ref >> 1
        if ref & 1:
            if n >= len(self.strings):
                _dfail("range", path, "unknown string reference")
            value, size = self.strings[n]
            self.budget.charge_bytes(size, path, DecodeError)
            return value

        block = self.block
        if block.isascii():
            end = self.offset + n
            size = n
            if end > len(block):
                _dfail("range", path, "string past end of block")
        else:
            # Locate the UTF-16 boundary in Python code points and count its
            # UTF-8 bytes before allocating the substring.
            end = self.offset
            size = 0
            while n > 0 and end < len(block):
                cp = ord(block[end])
                n -= 2 if cp > 0xFFFF else 1
                size += 1 if cp < 128 else 2 if cp < 2048 else 3 if cp <= 0xFFFF else 4
                end += 1
            if n:
                _dfail("range", path, "string outside block or splits a scalar")
        if size > self.limits.max_byte_length:
            _dfail("limit", path, "string length exceeds limit")
        self.budget.charge_bytes(size, path, DecodeError)
        value = block[self.offset:end]
        self.offset = end
        self.strings.append((value, size))
        return value

    def index(self, entries: list[Any], path: str) -> Any:
        index = read_uleb(self)
        if index >= len(entries):
            _dfail("range", path, "index out of range")
        return entries[index]

    def count(self, node: _Node, path: str) -> int:
        count: int = node["length"] if "length" in node else read_uleb(self)
        if count > self.limits.max_items or count > self.remaining():
            _dfail("limit", path, "count exceeds item or remaining byte limit")
        self.budget.charge(count, path, DecodeError)
        return count

    def read(self, node: _Node, path: str, depth: int) -> Any:
        if depth > self.limits.max_depth:
            _dfail("depth", path, "nesting exceeds limit")
        node = self.plan.resolve(node)
        if node["kind"] == "oneOf":
            node = self.plan.resolve(self.index(node["variants"], path))
        record: dict[str, Any]
        if node["kind"] == "union":
            entry = self.index(node["variants"], path)
            record = {node["tag"]: entry["name"]}
            node = self.plan.resolve(entry["type"])
        elif node["kind"] == "struct":
            record = {}
        kind = node["kind"]
        if kind == "json":
            marker = self.u8()
            if marker == 0:
                return None
            if marker <= 2:
                return marker == 2
            if marker > 7:
                _dfail("marker", path, "invalid JSON marker")
            kind = ("int", "float64", "string", "array", "map")[marker - 3]

        if kind == "array":
            items = []
            element = node.get("element", node)
            for i in range(self.count(node, path)):
                items.append(self.read(element, f"{path}[{i}]", depth + 1))
            return items
        if kind == "map":
            record = {}
            child = node.get("value", node)
            for i in range(self.count(node, path)):
                key = self.string(path)
                if key in record:
                    _dfail("duplicate", path, "duplicate key")
                record[key] = self.read(child, f"{path}[{i}]", depth + 1)
            return record
        if kind == "struct":
            fields = node["fields"]
            presence = iter(read_bitmap(self, sum(bool(f.get("optional")) for f in fields), path))
            nulls = iter(read_bitmap(self, sum(bool(f.get("nullable")) for f in fields), path))
            for field in fields:
                name = field["name"]
                present = not field.get("optional") or next(presence)
                null = field.get("nullable") and next(nulls)
                if not present:
                    if null:
                        _dfail("bitmap", path, "null bit set for absent field")
                elif null:
                    record[name] = None
                else:
                    record[name] = self.read(field["type"], f"{path}.{name}", depth + 1)
            return record
        if kind == "nullable":
            marker = self.u8()
            if marker > 1:
                _dfail("marker", path, "invalid nullable marker")
            if marker == 0:
                return None
            return self.read(node["inner"], path, depth + 1)
        if kind == "string":
            return self.string(path)
        if kind == "bytes":
            size = read_uleb(self)
            if size > self.limits.max_byte_length:
                _dfail("limit", path, "bytes length exceeds limit")
            self.budget.charge_bytes(size, path, DecodeError)
            return self.take(size)
        if kind == "bool":
            marker = self.u8()
            if marker > 1:
                _dfail("marker", path, "invalid boolean")
            return bool(marker)
        if kind == "int":
            return _decode_int_value(node, read_uleb(self), path)
        if kind == "float64":
            raw = self.take(8)
            number = struct.unpack("<d", raw)[0]
            if not math.isfinite(number) or (number == 0 and raw[-1] == 128):
                _dfail("float", path, "non-finite or negative zero")
            if node["kind"] == "json" and _is_safe_int(number):
                _dfail("float", path, "JSON safe integer encoded as float")
            return number
        if kind == "enum":
            return self.index(node["members"], path)
        return node["value"]
