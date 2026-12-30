import json
import sys

import pytest

from conftest import load
from hyperfly import DecodeError, FingerprintMismatchError, HyperflyError, Limits, compile_ir, load_artifact

POOLED = load("pooled.json")
CASES = load("fingerprints.json")["cases"] + POOLED["validIR"]


@pytest.mark.parametrize("row", CASES, ids=lambda row: row["name"])
def test_load_artifact(row):
    codec = load_artifact(row["canonical"].encode(), row["fingerprint"].upper())
    assert codec.artifact == row["canonical"]


def test_recompile_before_verifying():
    codec = compile_ir({"kind": "map", "value": {"kind": "int", "min": 0}}, plan="pooled")
    text = json.dumps(json.loads(codec.artifact), sort_keys=True, indent=2).replace('"min": 0', '"min": -0.0')
    loaded = load_artifact(text, codec.fingerprint, limits=Limits(max_items=1))
    assert loaded.artifact == codec.artifact
    assert loaded.decode(codec.encode({"x": 0})) == {"x": 0}
    with pytest.raises(DecodeError) as err:
        loaded.decode(codec.encode({"x": 1, "y": 2}))
    assert err.value.code == "limit"
    with pytest.raises(FingerprintMismatchError) as mismatch:
        load_artifact(text.replace("-0.0", "1"), codec.fingerprint)
    assert mismatch.value.expected == codec.fingerprint
    assert mismatch.value.actual != codec.fingerprint


@pytest.mark.parametrize("text,code", [
    (b"\xff", "artifact"), ("{", "artifact"), ("NaN", "artifact"),
    ("null", "ir"), ("[]", "ir"), ("{}", "ir"), ("1" * 5000, "ir"),
])
def test_bad_text(text, code):
    with pytest.raises(HyperflyError) as err:
        load_artifact(text, "0" * 32)
    assert err.value.code == code


@pytest.mark.parametrize("fingerprint", ["", "a" * 31, "a" * 33, "g" * 32, "a" * 32 + "\n", None])
def test_bad_fingerprint_before_parse(fingerprint):
    with pytest.raises(HyperflyError) as err:
        load_artifact("{", fingerprint)
    assert err.value.code == "fingerprint"


@pytest.mark.parametrize("patch", [
    {"extra": True}, {"ir": None}, {"wire": True}, {"wire": 2},
    {"plan": []}, {"plan": {"layout": "pooled"}}, {"plan": {"layout": [], "version": 1}},
    {"plan": {"layout": "pooled", "version": 1, "extra": False}},
    {"plan": {"layout": "other", "version": 1}}, {"plan": {"layout": "pooled", "version": True}},
    {"plan": {"layout": "pooled", "version": 2}}, {"plan": {"layout": "row", "version": 1}},
    {"profile": None}, {"profile": {"columns": [{"leaf": 0, "dict": ["a"]}]}},
])
def test_invalid_content(patch):
    codec = compile_ir({"kind": "json"}, plan="pooled")
    with pytest.raises(HyperflyError) as err:
        load_artifact(json.dumps({**json.loads(codec.artifact), **patch}), codec.fingerprint)
    assert err.value.code == "ir"


def test_deep_artifacts():
    row = next(r for r in POOLED["validIR"] if r["name"] == "nesting-512-through-defs")
    limit = sys.getrecursionlimit()
    try:
        sys.setrecursionlimit(300)
        assert load_artifact(row["canonical"], row["fingerprint"]).artifact == row["canonical"]
        with pytest.raises(HyperflyError) as err:
            load_artifact("[" * 600 + "0," + "]" * 600, row["fingerprint"])
        assert err.value.code == "artifact"
    finally:
        sys.setrecursionlimit(limit)
    text = '{"wire":1,"plan":{"layout":"pooled","version":1},"ir":' + (
        '{"kind":"map","value":' * 4000 + '{"kind":"json"}' + "}" * 4000
    ) + "}"
    with pytest.raises(HyperflyError) as err:
        load_artifact(text, row["fingerprint"])
    assert err.value.code == "ir"
