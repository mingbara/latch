"""Check the generated contract against the HTTP table in docs/backend/spec.md."""

import json
import re
from pathlib import Path
from urllib.parse import unquote

from openapi_spec_validator import validate
from jsonschema import Draft202012Validator

ROOT = Path(__file__).resolve().parents[1]


def resolve(ref):
    """Resolve local JSON pointers only, including references in unused components."""
    assert ref.startswith("#/"), f"Expected a local reference: {ref}"
    value = document
    for part in unquote(ref[2:]).split("/"):
        key = part.replace("~1", "/").replace("~0", "~")
        value = value[int(key) if isinstance(value, list) else key]
    return value


def check_refs(value):
    if isinstance(value, list):
        for item in value:
            check_refs(item)
    elif isinstance(value, dict):
        if "$ref" in value:
            resolve(value["$ref"])
        for item in value.values():
            check_refs(item)


def deref(value):
    return resolve(value["$ref"]) if "$ref" in value else value


def check_request_cases(method, path, body):
    """Check cases where field presence and null have different HTTP meanings."""
    cases = {
        ("patch", "/roles/{id}"): [
            ({"description": None}, True),
            ({"name": "Reader"}, True),
            ({"name": "Reader", "description": "Directory"}, True),
            ({"name": None}, False),
            ({}, False),
            ({"is_builtin": True}, False),
        ],
        ("put", "/roles/{id}/permissions"): [
            ({"permission_ids": []}, True),
            ({}, False),
        ],
        ("put", "/users/{id}/roles"): [({"role_ids": []}, True), ({}, False)],
        ("post", "/auth/register"): [
            ({"email": "reader@example.test", "password": "local-only-example-1234",
              "role_ids": []}, False),
        ],
    }
    schema = body["content"]["application/json"]["schema"]
    validator = Draft202012Validator(document).evolve(schema=schema)
    for payload, valid in cases.get((method, path), []):
        assert validator.is_valid(payload) == valid, payload


def check_content(body):
    media = body["content"]["application/json"]
    schema = media["schema"]
    validator = Draft202012Validator(document).evolve(schema=schema)
    if "example" in media:
        validator.validate(media["example"])
    for example in media.get("examples", {}).values():
        validator.validate(deref(example)["value"])
    return deref(schema)


def check_operation(method, path, operation, requirement, status):
    authenticated = requirement not in {"公開", "可重複"}
    security = operation.get("security", document.get("security", []))
    if authenticated:
        assert security == [{cookie: []}]
        assert "401" in operation["responses"]
    else:
        assert not security or {} in security
    if "." in requirement:
        assert requirement in operation["description"]
        assert operation["x-required-permission"] == requirement
        assert operation.get("x-requires-admin", False) == (method != "get")
        assert "403" in operation["responses"]
    if method != "get":
        headers = [deref(p) for p in operation.get("parameters", [])]
        csrf, = [p for p in headers if p["in"] == "header"
                 and p["name"].lower() == "x-csrf-protection"]
        assert csrf["required"] and csrf["schema"].get("enum") == ["1"]
        assert any(h["name"] == "Origin" and h["required"] for h in headers)
        assert "403" in operation["responses"]
        empty = path == "/auth/logout" or method == "delete"
        assert ("requestBody" in operation) != empty
        if not empty:
            body = deref(operation["requestBody"])
            assert body["required"]
            check_content(body)
            media = body["content"]["application/json"]
            example = {**media["example"], "unknown_field": True}
            validator = Draft202012Validator(document).evolve(schema=media["schema"])
            assert not validator.is_valid(example), "Unexpected fields must be rejected"
            check_request_cases(method, path, body)
    if path in {"/users", "/roles"} and method == "get":
        params = {p["name"]: p for p in map(deref, operation["parameters"])}
        for name, default in [("page", 1), ("per_page", 20)]:
            param = params[name]
            assert param["in"] == "query" and not param.get("required")
            assert param["schema"]["default"] == default
            assert param["schema"]["minimum"] == 1
        assert params["per_page"]["schema"]["maximum"] == 100
    responses = operation["responses"]
    assert status in responses
    if path in {"/auth/login", "/auth/logout", "/auth/password"}:
        assert "Set-Cookie" in deref(responses[status])["headers"]
    if path in {"/auth/login", "/auth/register"}:
        assert "429" in responses
    for code, response in responses.items():
        response = deref(response)
        if code == "204":
            assert "content" not in response
            continue
        schema = check_content(response)
        if code.startswith(("4", "5")):
            error = deref(schema["properties"]["error"])
            assert {"code", "message"} <= set(error["required"])
        if code == "429":
            assert "retry-after" in {h.lower() for h in response["headers"]}


document = json.loads((ROOT / "contracts" / "openapi.json").read_text())
assert document["openapi"].startswith("3.1.")
check_refs(document)
validate(document)
cookie, = [name for name, scheme in document["components"]["securitySchemes"].items()
           if scheme.get("type") == "apiKey" and scheme.get("in") == "cookie"
           and scheme.get("name") == "latch_session"]

table = (ROOT / "docs" / "backend" / "spec.md").read_text().split("## 6. HTTP 契約\n", 1)[1].split("###", 1)[0]
rows = re.findall(r"^\| ([A-Z]+) (/\S+) \| (\S+) \| [^|]+ \| (\d{3})", table, re.M)
expected = {(m.lower(), p): (permission, code) for m, p, permission, code in rows}
expected["get", "/ready"] = ("公開", "200")
actual = {(m, p): op for p, item in document["paths"].items()
          for m, op in item.items() if m in "get put post delete patch head options trace".split()}
assert len(expected) == 17
assert expected.keys() == actual.keys(), expected.keys() ^ actual.keys()
assert len({op["operationId"] for op in actual.values()}) == len(expected)
for key, op in actual.items():
    try:
        check_operation(*key, op, *expected[key])
    except Exception as error:
        raise ValueError(f"Contract mismatch for {key}") from error
print(f"Validated OpenAPI {document['openapi']} and {len(actual)} operations")
