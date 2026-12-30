import json

import pytest

from hyperfly import CodecRegistry, DecodeError, Limits, compile_ir
from hyperfly.http import RequestError, decode_request, decode_response, encode_for, negotiate

ENTRY = {"kind": "ref", "name": "entry"}
IR = {
    "kind": "defs",
    "defs": [
        {"name": "blob", "type": {"kind": "bytes"}},
        {"name": "leaf", "type": {"kind": "struct", "fields": [
            {"name": "data", "type": {"kind": "oneOf", "variants": [
                {"kind": "ref", "name": "blob"}, {"kind": "int"},
            ]}},
        ]}},
        {"name": "entry", "type": {"kind": "union", "tag": "k", "variants": [
            {"name": "leaf", "type": {"kind": "ref", "name": "leaf"}},
            {"name": "branch", "type": {"kind": "struct", "fields": [
                {"name": "items", "type": {"kind": "map", "value": ENTRY}},
            ]}},
        ]}},
    ],
    "root": {"kind": "nullable", "inner": {"kind": "oneOf", "variants": [ENTRY, {"kind": "bool"}]}},
}
CODEC = compile_ir(IR, plan="pooled", limits=Limits(max_items=1))
REGISTRY = CodecRegistry([CODEC])


def test_nested_bytes_on_fallback():
    value = {"k": "branch", "items": {"__proto__": {"k": "leaf", "data": b"\xfb\xff"}, "": {"k": "leaf", "data": 3}}}
    body, headers = encode_for(negotiate(CODEC.fingerprint, REGISTRY), value)
    assert headers["Content-Type"] == "application/json"
    parsed = json.loads(body)
    assert parsed["items"]["__proto__"]["data"] == "+/8="
    parsed["items"][""]["ignored"] = "not base64"
    for payload in (body, json.dumps(parsed).encode()):
        assert decode_response("application/json", payload, REGISTRY) == ("json", value)
        assert decode_request("application/json", None, payload, REGISTRY) == ("json", value)


@pytest.mark.parametrize("body", [
    b'{"k":"leaf","data":"AB=="}', b'{"k":"leaf","data":false}', b'{"k":"leaf"}',
    b'{"k":"branch","items":[]}', b'{"k":"branch","items":{"a":{"k":"leaf","data":"?"}}}',
    b'{"k":[]}', b'{"k":"unknown"}', b'{}', b'[]',
])
def test_bad_fallback(body):
    with pytest.raises(DecodeError) as response:
        decode_response("application/json", body, REGISTRY)
    assert response.value.code == "json"
    with pytest.raises(RequestError) as request:
        decode_request("application/json", None, body, REGISTRY)
    assert request.value.status == 400
    assert request.value.__cause__.code == "json"


def test_json_numbers_are_binary64():
    registry = CodecRegistry([compile_ir({"kind": "json"}, plan="pooled")])
    body = b'{"a":[9007199254740993,3,1e30,false,null,"AA=="]}'
    _, result = decode_response("application/json", body, registry)
    assert result["a"] == [2.0**53, 3.0, 1e30, False, None, "AA=="]
    assert all(type(v) is float for v in result["a"][:3])
    with pytest.raises(DecodeError) as err:
        decode_response("application/json", b'{"a":[1e400]}', registry)
    assert err.value.code == "json"
