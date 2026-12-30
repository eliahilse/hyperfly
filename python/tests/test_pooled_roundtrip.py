from random import Random

import pytest

from conftest import load
from hyperfly import DecodeError, EncodeError, HyperflyError, Limits, compile_ir
from test_vectors import deep_eq

REF = {"kind": "ref", "name": "item"}
TREE = {
    "kind": "defs",
    "defs": [
        {"name": "item", "type": {"kind": "oneOf", "variants": [
            {"kind": "ref", "name": "node"}, {"kind": "int"}, {"kind": "bytes"},
        ]}},
        {"name": "node", "type": {"kind": "union", "tag": "kind", "variants": [
            {"name": "next", "type": {"kind": "ref", "name": "next"}},
            {"name": "group", "type": {"kind": "struct", "fields": [
                {"name": "children", "type": {"kind": "array", "element": REF}},
                {"name": "labels", "type": {"kind": "map", "value": {"kind": "string"}}},
                {"name": "meta", "type": {"kind": "json"}, "optional": True},
            ]}},
        ]}},
        {"name": "next", "type": {"kind": "struct", "fields": [
            {"name": "child", "type": REF},
            {"name": "note", "type": {"kind": "string"}, "optional": True, "nullable": True},
        ]}},
    ],
    "root": REF,
}
STRINGS = ["", "abc", "\x00", "__proto__", "\ufeff", "e\u0301", "é", "中文", "🌙", "🌙a🌙", "\U0010ffff"]


def tree(rng, depth):
    choice = rng.randrange(4 if depth else 2)
    if choice == 0:
        return rng.randrange(1 - 2**53, 2**53)
    if choice == 1:
        return rng.randbytes(rng.randrange(24))
    if choice == 2:
        node = {"kind": "next", "child": tree(rng, depth - 1)}
        if rng.randrange(3):
            node["note"] = rng.choice([None, *STRINGS])
        return node
    node = {
        "kind": "group",
        "children": [tree(rng, depth - 1) for _ in range(rng.randrange(5))],
        "labels": {rng.choice(STRINGS): rng.choice(STRINGS) for _ in range(rng.randrange(8))},
    }
    if rng.randrange(2):
        node["meta"] = [True, False, None, rng.random(), 1e100, rng.choice(STRINGS), node["labels"]]
    return node


def test_seeded_round_trips():
    codec = compile_ir(TREE, plan="pooled")
    rng = Random(9337)
    for _ in range(1000):
        value = tree(rng, 8)
        body = codec.encode_body(value)
        decoded = codec.decode_body(memoryview(body))
        assert deep_eq(decoded, value)
        assert codec.encode_body(decoded) == body


def damaged(rng, body):
    for i in range(len(body)):
        yield body[:i]
        yield body[:i] + bytes([body[i] ^ (1 << rng.randrange(8))]) + body[i + 1:]
    for _ in range(32):
        yield rng.randbytes(rng.randrange(80)) + b"\0" * 4


def test_seeded_damage_at_default_limits():
    rng = Random(7301)
    for row in load("pooled.json")["valid"]:
        codec = compile_ir(row["ir"], plan="pooled")
        for data in damaged(rng, bytes.fromhex(row["hex"])):
            try:
                value = codec.decode_body(data)
            except DecodeError as error:
                assert error.code in {
                    "truncated", "trailing", "varint", "bitmap", "marker", "range",
                    "float", "utf8", "duplicate", "depth", "limit",
                }
            else:
                assert deep_eq(codec.decode_body(codec.encode_body(value)), value)


def test_transparent_nodes_at_default_depth():
    codec = compile_ir(TREE, plan="pooled")
    value = 0
    for _ in range(64):
        value = {"kind": "next", "child": value}
    body = codec.encode_body(value)
    assert codec.decode_body(body) == value
    with pytest.raises(EncodeError) as err:
        codec.encode_body({"kind": "next", "child": value})
    assert err.value.code == "depth"
    # oneOf, union, presence and null bitmaps per level
    with pytest.raises(DecodeError) as err:
        codec.decode_body(b"\0" * (4 * 5000) + body)
    assert err.value.code == "depth"


def test_long_nonrecursive_definition_graph():
    defs = [{"name": "0", "type": {"kind": "bool"}}]
    for i in range(1, 2000):
        defs.append({"name": str(i), "type": {"kind": "struct", "fields": [
            {"name": "x", "type": {"kind": "ref", "name": str(i - 1)}},
        ]}})
    ir = {"kind": "defs", "defs": defs, "root": {"kind": "array", "element": {"kind": "ref", "name": "1999"}}}
    codec = compile_ir(ir, plan="pooled")
    assert codec.decode(codec.encode([])) == []
    defs[0]["type"] = {"kind": "literal", "value": True}
    with pytest.raises(HyperflyError) as err:
        compile_ir(ir, plan="pooled")
    assert err.value.code == "ir"


def test_duplicate_introductions_and_shared_references():
    codec = compile_ir({"kind": "array", "element": {"kind": "string"}}, plan="pooled")
    body = b"\x03\x06\x06\x03abcabc\x06\0\0\0"
    strings = codec.decode_body(body)
    assert strings == ["abc"] * 3
    assert strings[1] is strings[2]
    assert codec.encode_body(strings) == b"\x03\x06\x01\x01abc\x03\0\0\0"


@pytest.mark.parametrize("node", [{"kind": "json"}, {"kind": "map", "value": {"kind": "bool"}}])
def test_map_error_order(node):
    class Repeated(dict):
        def items(self):
            yield "k", True
            yield "k", object()

    for limit, code in [(1, "limit"), (2, "duplicate")]:
        codec = compile_ir(node, plan="pooled", limits=Limits(max_total_bytes=limit))
        with pytest.raises(EncodeError) as err:
            codec.encode_body(Repeated(a=True, b=True))
        assert err.value.code == code
    with pytest.raises(EncodeError) as err:
        codec.encode_body({1: True})
    assert err.value.code == "type"


def test_json_number_types():
    codec = compile_ir({"kind": "json"}, plan="pooled")
    values = codec.decode(codec.encode([3.0, -0.0, float(2**53), 1.25]))
    assert [type(x) for x in values] == [int, int, float, float]
    for value, code in [(2**53, "type"), (float("nan"), "float"), (float("inf"), "float")]:
        with pytest.raises(EncodeError) as err:
            codec.encode(value)
        assert err.value.code == code


def test_pooled_refuses_profiles_and_model_adapter_remains_restricted():
    import pydantic
    from hyperfly.pydantic import compile as compile_model

    class Flag(pydantic.BaseModel):
        on: bool

    with pytest.raises(HyperflyError) as err:
        compile_ir(TREE, plan="pooled", profile={"version": 1})
    assert err.value.code == "ir"
    with pytest.raises(HyperflyError) as err:
        compile_model(Flag, plan="pooled")
    assert err.value.code == "options"
