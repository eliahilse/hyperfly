import pytest

from conftest import load
from hyperfly import HyperflyError, compile_ir, fingerprint_of, serialize_artifact, validate_ir

VECTORS = load("pooled.json")


def cases(group):
    return pytest.mark.parametrize("row", VECTORS[group], ids=lambda row: row["name"])


@cases("validIR")
def test_valid_ir(row):
    validate_ir(row["ir"], plan="pooled")
    text = serialize_artifact(row["ir"], "pooled")
    assert text == row["canonical"]
    assert fingerprint_of(text).hex() == row["fingerprint"]


@cases("invalidIR")
def test_invalid_ir(row):
    with pytest.raises(HyperflyError) as err:
        validate_ir(row["ir"], plan="pooled")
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
    with pytest.raises(HyperflyError) as err:
        compile_ir({"kind": "struct", "fields": [{"name": "x", "type": node}]}, plan=plan)
    assert err.value.code == "ir"
