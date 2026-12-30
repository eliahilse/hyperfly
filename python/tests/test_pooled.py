import pytest

from conftest import load
from hyperfly import DecodeError, EncodeError, HyperflyError, Limits, compile_ir, fingerprint_of, serialize_artifact, validate_ir
from test_limits import FIELDS
from test_vectors import deep_eq

VECTORS = load("pooled.json")


def cases(group):
    return pytest.mark.parametrize("row", VECTORS[group], ids=lambda row: row["name"])


@cases("validIR")
def test_valid_ir(row):
    validate_ir(row["ir"], plan="pooled")
    text = serialize_artifact(row["ir"], "pooled")
    assert compile_ir(row["ir"], plan="pooled").artifact == text == row["canonical"]
    assert fingerprint_of(text).hex() == row["fingerprint"]


@cases("invalidIR")
def test_invalid_ir(row):
    for check in (validate_ir, compile_ir):
        with pytest.raises(HyperflyError) as err:
            check(row["ir"], plan="pooled")
        assert err.value.code == row["error"]
    with pytest.raises(HyperflyError) as err:
        serialize_artifact(row["ir"], "pooled")
    assert err.value.code == row["error"]


@pytest.mark.parametrize("plan", ["row", "columnar"])
@pytest.mark.parametrize("node", [
    {"kind": "json"},
    {"kind": "ref", "name": "a"},
    {"kind": "map", "value": {"kind": "string"}},
    {"kind": "oneOf", "variants": [{"kind": "bool"}, {"kind": "int"}]},
    {"kind": "union", "tag": "k", "variants": [{"name": "a", "type": {"kind": "struct", "fields": []}}]},
    {"kind": "defs", "defs": [{"name": "a", "type": {"kind": "bool"}}], "root": {"kind": "ref", "name": "a"}},
])
def test_new_kinds_require_pooled(plan, node):
    ir = {"kind": "struct", "fields": [{"name": "x", "type": node}]}
    with pytest.raises(HyperflyError) as err:
        compile_ir(ir, plan=plan)
    assert err.value.code == "ir"
    with pytest.raises(HyperflyError) as err:
        serialize_artifact(ir, plan)
    assert err.value.code == "ir"


def test_all_sections_covered():
    assert set(VECTORS) == {"description", "valid", "invalidDecode", "invalidEncode", "validIR", "invalidIR"}


def codec_for(row):
    limits = Limits(**{FIELDS[k]: v for k, v in row.get("limits", {}).items()})
    return compile_ir(row["ir"], plan="pooled", limits=limits)


def revive(value):
    if isinstance(value, list):
        return [revive(item) for item in value]
    if isinstance(value, dict):
        if set(value) == {"$utf16"}:
            raw = b"".join(u.to_bytes(2, "little") for u in value["$utf16"])
            return raw.decode("utf-16-le", "surrogatepass")
        if set(value) == {"$bytes"}:
            return bytes.fromhex(value["$bytes"])
        if set(value) == {"$entries"}:
            return {revive(k): revive(v) for k, v in value["$entries"]}
        return {k: revive(v) for k, v in value.items()}
    return value


@cases("valid")
def test_valid(row):
    codec = codec_for(row)
    assert codec.fingerprint == row["fingerprint"]
    value = revive(row["value"])
    body = bytes.fromhex(row["hex"])
    assert codec.encode_body(value) == body
    assert deep_eq(codec.decode_body(body), value)
    assert deep_eq(codec.decode(codec.encode(value)), value)


@cases("invalidDecode")
def test_invalid_decode(row):
    codec = codec_for(row)
    with pytest.raises(DecodeError) as err:
        codec.decode_body(bytes.fromhex(row["hex"]))
    assert err.value.code == row["error"]


@cases("invalidEncode")
def test_invalid_encode(row):
    codec = codec_for(row)
    with pytest.raises(EncodeError) as err:
        codec.encode_body(revive(row["value"]))
    assert err.value.code == row["error"]
