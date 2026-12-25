"""Tests for the contract compatibility check (scripts/spec/contract_compat.py, SD-04): every rule in both
directions of the data, references and cycles, what the check does not understand, accepted breaks, and the
choice of the base in real git repositories. Run: pytest scripts/spec/test_contract_compat.py"""

from __future__ import annotations

import copy
import json
import subprocess
import sys
from pathlib import Path
from typing import Any

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import contract_compat as cc  # noqa: E402

IN, OUT = cc.INPUT, cc.OUTPUT
FILE = "schemas/x.json"
MAPPING = "schemas/mapping/mapping.v1.json"
RESULT = "schemas/result/result.v1.json"
STRING = {"type": "string"}


def obj(props: dict[str, Any], required: tuple[str, ...] = (), closed: bool = False) -> dict[str, Any]:
    out: dict[str, Any] = {"type": "object", "properties": props, "required": list(required)}
    return out | {"additionalProperties": False} if closed else out


def found(old: Any, new: Any, *directions: str) -> list[str]:
    return [str(f) for f in cc.compare_schema(FILE, old, new, directions)]


def one(old: Any, new: Any, direction: str, text: str) -> None:
    """Exactly one finding, with this text."""
    findings = found(old, new, direction)
    assert len(findings) == 1 and text in findings[0], findings


# ---------------------------------------------------------------------------------------------
# JSON Schema rules. Each row narrows the accepted values: breaking for an input, fine for an output.
# Read backwards it widens them: fine for an input, breaking for an output.

NARROWING = {
    "type removed": ({"type": ["string", "null"]}, STRING),
    "number to integer": ({"type": "number"}, {"type": "integer"}),
    "type added to an open schema": ({}, STRING),
    "enum value removed": ({"enum": ["a", "b"]}, {"enum": ["a"]}),
    "free text to enum": (STRING, {"type": "string", "enum": ["a"]}),
    "enum to const": ({"enum": ["a", "b"]}, {"const": "a"}),
    "boolean to const": ({"type": "boolean"}, {"const": True}),
    "minimum raised": ({"type": "integer", "minimum": 0}, {"type": "integer", "minimum": 1}),
    "minimum added": ({"type": "integer"}, {"type": "integer", "minimum": 0}),
    "minimum made exclusive": ({"type": "number", "minimum": 0}, {"type": "number", "exclusiveMinimum": 0}),
    "maximum lowered": ({"type": "integer", "maximum": 9}, {"type": "integer", "maximum": 8}),
    "exclusive maximum added": ({"type": "number"}, {"type": "number", "exclusiveMaximum": 8}),
    "minLength raised": ({"type": "string", "minLength": 1}, {"type": "string", "minLength": 2}),
    "maxLength added": (STRING, {"type": "string", "maxLength": 5}),
    "minItems added": ({"type": "array"}, {"type": "array", "minItems": 1}),
    "maxItems lowered": ({"type": "array", "maxItems": 5}, {"type": "array", "maxItems": 4}),
    "minProperties added": ({"type": "object"}, {"type": "object", "minProperties": 1}),
    "maxProperties added": ({"type": "object"}, {"type": "object", "maxProperties": 1}),
    "pattern added": (STRING, {"type": "string", "pattern": "^a"}),
    "format added": ({"type": "integer"}, {"type": "integer", "format": "int64"}),
    "multipleOf coarser": ({"type": "number", "multipleOf": 0.1}, {"type": "number", "multipleOf": 0.2}),
    "uniqueItems added": ({"type": "array"}, {"type": "array", "uniqueItems": True}),
    "item type narrowed": (
        {"type": "array", "items": {"type": ["string", "null"]}},
        {"type": "array", "items": STRING},
    ),
    "tuple position narrowed": (
        {"type": "array", "prefixItems": [{"type": "number"}]},
        {"type": "array", "prefixItems": [{"type": "integer"}]},
    ),
    "tuple closed": (
        {"type": "array", "prefixItems": [STRING]},
        {"type": "array", "prefixItems": [STRING], "items": False},
    ),
    "map values narrowed": (
        {"type": "object", "additionalProperties": {"type": "number"}},
        {"type": "object", "additionalProperties": {"type": "integer"}},
    ),
    "object closed": ({"type": "object"}, {"type": "object", "additionalProperties": False}),
    "variant removed": ({"anyOf": [STRING, {"type": "null"}]}, {"anyOf": [STRING]}),
    "exclusive variant removed": ({"oneOf": [{"const": "a"}, {"const": "b"}]}, {"oneOf": [{"const": "a"}]}),
    "nullable written as a union": ({"type": ["string", "null"]}, {"anyOf": [STRING]}),
    "nothing allowed": (STRING, False),
}


@pytest.mark.parametrize("name", NARROWING)
def test_a_narrowed_schema_breaks_inputs_only(name: str) -> None:
    wide, narrow = NARROWING[name]
    assert len(found(wide, narrow, IN)) == 1
    assert found(wide, narrow, OUT) == []


@pytest.mark.parametrize("name", NARROWING)
def test_a_widened_schema_breaks_outputs_only(name: str) -> None:
    wide, narrow = NARROWING[name]
    assert len(found(narrow, wide, OUT)) == 1
    assert found(narrow, wide, IN) == []


@pytest.mark.parametrize("key,old,new", [("pattern", "^a", "^b"), ("format", "int32", "uint32")])
def test_a_changed_pattern_or_format_breaks_both_directions(key: str, old: str, new: str) -> None:
    kind = "string" if key == "pattern" else "integer"
    for direction in (IN, OUT):
        one({"type": kind, key: old}, {"type": kind, key: new}, direction, key)


def test_each_lost_or_new_enum_value_is_named() -> None:
    old, new = {"enum": ["a", "b", "c"]}, {"enum": ["a", "d"]}
    assert [f.split(": ", 1)[1] for f in found(old, new, IN)] == [
        'input: value "b" is no longer accepted',
        'input: value "c" is no longer accepted',
    ]
    one(old, new, OUT, 'value "d" is new')


def test_a_new_property() -> None:
    old = obj({"a": STRING}, ("a",))
    optional, required = obj({"a": STRING, "b": STRING}, ("a",)), obj({"a": STRING, "b": STRING}, ("a", "b"))
    assert found(old, optional, IN, OUT) == []
    one(old, required, IN, 'property "b" is now required')
    assert found(old, required, OUT) == []


def test_a_new_property_of_a_closed_object() -> None:
    old, new = obj({"a": STRING}, closed=True), obj({"a": STRING, "b": STRING}, closed=True)
    assert found(old, new, IN) == []
    one(old, new, OUT, 'property "b" is new in an object that allowed no others')


def test_a_new_property_replaces_the_rule_for_additional_properties() -> None:
    old = {"type": "object", "additionalProperties": {"type": "number"}}
    new = old | {"properties": {"b": {"type": "integer"}}}
    one(old, new, IN, "#/properties/b: ")
    assert found(old, new, OUT) == []
    one(old, old | {"properties": {"b": STRING}}, OUT, "#/properties/b: ")


@pytest.mark.parametrize("closed", [True, False])
def test_a_removed_property_breaks_both_directions(closed: bool) -> None:
    old, new = obj({"a": STRING, "b": STRING}, ("b",), closed), obj({"a": STRING}, (), closed)
    for direction in (IN, OUT):
        one(old, new, direction, 'property "b" was removed')


def test_required_and_optional() -> None:
    must, may = obj({"a": STRING}, ("a",)), obj({"a": STRING})
    one(may, must, IN, 'property "a" is now required')
    assert found(may, must, OUT) == []
    one(must, may, OUT, 'property "a" is no longer always present')
    assert found(must, may, IN) == []


def test_a_document_that_is_written_and_read_is_checked_in_both_directions() -> None:
    old = {"type": "integer", "minimum": 0, "maximum": 9}
    new = {"type": "integer", "minimum": 1, "maximum": 10}
    both = found(old, new, IN, OUT)
    assert len(both) == 2 and "input" in both[0] and "output" in both[1]


def test_annotations_are_not_breaking() -> None:
    old = obj({"a": STRING | {"description": "x", "examples": ["1"]}}) | {"title": "T"}
    new = obj({"a": STRING | {"description": "y", "deprecated": True, "$comment": "z"}}) | {"description": "D", "$defs": {"U": {}}}
    assert found(old, new, IN, OUT) == []


def test_a_property_named_like_a_keyword_is_a_property() -> None:
    old = obj({"title": STRING, "description": STRING, "$ref": STRING})
    one(old, obj({"title": STRING, "$ref": STRING}), OUT, 'property "description" was removed')


def test_a_changed_default_of_an_input_needs_review() -> None:
    old, new = {"type": "integer", "default": 1}, {"type": "integer", "default": 2}
    one(old, new, IN, "default")
    one(old, {"type": "integer"}, IN, "default")
    assert found({"type": "integer"}, new, IN) == []
    assert found(old, new, OUT) == []


# ---------------------------------------------------------------------------------------------
# Unions


def tagged(name: str, **props: Any) -> dict[str, Any]:
    return obj({"op": {"const": name}, **props}, ("op", *props))


def test_a_variant_is_compared_with_its_counterpart() -> None:
    old = {"oneOf": [tagged("add", n={"type": "number"}), tagged("del")]}
    new = {"oneOf": [tagged("del"), tagged("new"), tagged("add", n={"type": "integer"})]}
    one(old, new, IN, "#/oneOf/0/properties/n: ")
    one(old, new, OUT, '"new"')


def test_externally_tagged_variants_are_told_apart() -> None:
    old = {"oneOf": [obj({"a": STRING}, ("a",), True), obj({"b": STRING}, ("b",), True)]}
    new = {"oneOf": [*old["oneOf"], obj({"c": STRING}, ("c",), True)]}
    assert found(old, new, IN) == []
    one(old, new, OUT, '"c"')


def test_a_one_of_with_overlapping_variants_needs_review() -> None:
    old = {"oneOf": [obj({"a": STRING}, ("a",))]}
    new = {"oneOf": [obj({"a": STRING}, ("a",)), obj({"b": STRING}, ("b",))]}
    one(old, new, IN, "exclude each other")
    assert found(new, new, IN, OUT) == []


def test_a_nested_one_of_with_overlapping_variants_is_compared_as_a_whole() -> None:
    choice = {"oneOf": [{"required": ["a"]}, {"required": ["b"]}]}
    old = {"oneOf": [tagged("x") | choice, tagged("y")]}
    new = {"oneOf": [tagged("x", n=STRING) | choice, tagged("y"), tagged("z")]}
    one(old, new, IN, 'property "n" is now required')
    one(old, new, OUT, '"z"')


def test_an_unchanged_one_of_beside_a_change_is_not_reported() -> None:
    choice = {"oneOf": [{"required": ["a"]}, {"required": ["b"]}]}
    old, new = obj({"a": STRING, "b": STRING}) | choice, obj({"a": STRING, "b": STRING, "c": STRING}) | choice
    assert found(old, new, IN, OUT) == []
    one(old, new | {"required": ["c"]}, IN, 'property "c" is now required')


def test_a_union_with_shared_keywords() -> None:
    old = obj({"a": STRING}, ("a",)) | {"anyOf": [{"required": ["b"]}, {"required": ["c"]}]}
    new = obj({"a": STRING}, ("a",)) | {"anyOf": [{"required": ["b"]}]}
    assert len(found(old, new, IN)) == 1
    assert found(old, new, OUT) == []


# ---------------------------------------------------------------------------------------------
# References, allOf and cycles


def test_references_are_followed() -> None:
    def doc(kind: str) -> dict[str, Any]:
        return obj({"a": {"$ref": "#/$defs/A~1B"}}) | {"$defs": {"A/B": {"type": kind}}}

    one(doc("number"), doc("integer"), IN, FILE + "#/$defs/A~1B: ")
    assert found(doc("number"), doc("integer"), OUT) == []


def test_a_reference_and_the_same_schema_inline_are_equal() -> None:
    ref = obj({"a": {"$ref": "#/$defs/A", "description": "x"}}) | {"$defs": {"A": STRING}}
    assert found(ref, obj({"a": STRING}), IN, OUT) == []
    assert found(obj({"a": STRING}), ref, IN, OUT) == []


def test_all_of_is_merged() -> None:
    base = {"$defs": {"B": obj({"a": STRING}, ("a",))}}
    split = base | {"allOf": [{"$ref": "#/$defs/B"}, obj({"b": {"type": "integer"}}, ("b",))]}
    whole = obj({"a": STRING, "b": {"type": "integer"}}, ("a", "b"))
    assert found(split, whole, IN, OUT) == []
    assert found(whole, split, IN, OUT) == []
    one(split, obj({"a": STRING, "b": {"type": "integer"}}, ("a",)), OUT, 'property "b" is no longer always present')


def test_an_all_of_that_cannot_be_merged_needs_review() -> None:
    old = {"allOf": [obj({"a": STRING}, closed=True), obj({"b": STRING})]}
    new = {"allOf": [obj({"a": STRING}, closed=True), obj({"b": STRING, "c": STRING})]}
    one(old, new, IN, "allOf")


def test_a_union_that_contains_itself_needs_review() -> None:
    loop = {"$ref": "#/$defs/A", "$defs": {"A": {"type": "integer", "anyOf": [{"$ref": "#/$defs/A"}, {"type": "null"}]}}}
    findings = found({"type": "null"}, loop, IN)
    assert findings and "refers to itself" in findings[0]


def tree(leaf: dict[str, Any], name: str = "Node") -> dict[str, Any]:
    node = obj({"value": leaf, "next": {"anyOf": [{"$ref": f"#/$defs/{name}"}, {"type": "null"}]}}, ("value",))
    return {"$ref": f"#/$defs/{name}", "$defs": {name: node}}


def test_recursive_schemas_end() -> None:
    assert found(tree(STRING), tree(STRING), IN, OUT) == []
    assert found(tree(STRING), tree(STRING, "Renamed"), IN, OUT) == []
    findings = found(tree({"type": "number"}), tree({"type": "integer"}), IN)
    assert findings and all("/properties/value: " in f for f in findings)
    assert found(tree({"type": "number"}), tree({"type": "integer"}), OUT) == []


def test_the_same_break_at_two_places_is_reported_twice() -> None:
    old, new = ({"type": "array", "items": {"type": kind}} for kind in ("number", "integer"))
    findings = found(obj({"a": old, "b": old}), obj({"a": new, "b": new}), IN)
    assert [f.split(": ")[0] for f in findings] == [f"{FILE}#/properties/a/items", f"{FILE}#/properties/b/items"]


def test_a_reference_that_becomes_nullable() -> None:
    old = tree(STRING) | {"properties": {"n": {"$ref": "#/$defs/Node"}}}
    new = tree(STRING | {"description": "x"}) | {"properties": {"n": {"anyOf": [{"$ref": "#/$defs/Node"}, {"type": "null"}]}}}
    assert found(old, new, IN) == []
    one(old, new, OUT, "#/properties/n/anyOf/1: ")


def test_a_break_found_inside_a_cycle_is_not_forgotten_on_another_path() -> None:
    def doc(leaf: str) -> dict[str, Any]:
        a = obj({"b": {"$ref": "#/$defs/B"}, "leaf": {"type": leaf}})
        return {
            "$defs": {"A": a, "B": obj({"a": {"$ref": "#/$defs/A"}})},
            "anyOf": [obj({"k": {"const": 1}, "x": {"$ref": "#/$defs/A"}}, ("k",)), obj({"k": {"const": 2}, "x": {"$ref": "#/$defs/B"}}, ("k",))],
        }

    assert found(doc("number"), doc("integer"), IN) == [f"{FILE}#/$defs/A/properties/leaf: input: type number is no longer accepted"]


@pytest.mark.parametrize("ref", ["#/$defs/Gone", "other.json#/A", "#anchor"])
def test_a_reference_that_does_not_resolve_needs_review(ref: str) -> None:
    doc = obj({"a": {"$ref": ref}})
    one(doc, copy.deepcopy(doc), IN, ref)


def test_a_reference_to_itself_needs_review() -> None:
    one({"$ref": "#/$defs/A", "$defs": {"A": {"$ref": "#/$defs/A"}}}, STRING, IN, "circular")


# ---------------------------------------------------------------------------------------------
# What the check does not understand is reported


@pytest.mark.parametrize(
    "key,old,new",
    [
        ("not", {"const": 1}, {"const": 2}),
        ("patternProperties", {"^a": STRING}, {"^b": STRING}),
        ("if", {"const": 1}, None),
        ("dependentRequired", None, {"a": ["b"]}),
        ("x-vendor", 1, 2),
    ],
)
def test_an_unknown_keyword_that_changes_needs_review(key: str, old: Any, new: Any) -> None:
    a = {} if old is None else {key: old}
    b = {} if new is None else {key: new}
    for direction in (IN, OUT):
        one(a, b, direction, key)
        assert found(a, copy.deepcopy(a), direction) == []


def test_an_unknown_keyword_over_a_changed_reference_needs_review() -> None:
    def doc(kind: str) -> dict[str, Any]:
        return {"not": {"$ref": "#/$defs/A"}, "$defs": {"A": {"type": kind}}}

    one(doc("string"), doc("null"), OUT, "not")


@pytest.mark.parametrize("bad", [{"type": "text"}, {"minimum": "1"}, {"minimum": True}, {"items": [STRING]}, {"required": "a"}, {"enum": 1}, 7])
def test_a_malformed_schema_needs_review(bad: Any) -> None:
    one({}, bad, IN, "cannot be compared")


def test_a_changed_dialect_or_id_needs_review() -> None:
    one({"$id": "a"}, {"$id": "b"}, IN, "$id")
    one({"$schema": "a"}, {}, OUT, "$schema")


# ---------------------------------------------------------------------------------------------
# OpenAPI


def api() -> dict[str, Any]:
    ref = {"$ref": "#/components/schemas/Item"}
    return {
        "openapi": "3.1.0",
        "info": {"title": "T", "version": "1"},
        "security": [{"bearer": []}],
        "components": {
            "securitySchemes": {"bearer": {"type": "http", "scheme": "bearer"}},
            "schemas": {
                "Item": obj({"id": STRING, "n": {"type": "integer"}}, ("id",)),
                "New": obj({"n": {"type": "integer"}}, closed=True),
                "Unused": obj({"u": STRING}),
            },
        },
        "paths": {
            "/items": {
                "get": {
                    "operationId": "list",
                    "parameters": [{"name": "limit", "in": "query", "required": False, "schema": {"type": "integer", "maximum": 200}}],
                    "responses": {
                        "200": {"description": "OK", "headers": {"X-A": {"required": True, "schema": STRING}}, "content": {"application/json": {"schema": ref}}},
                        "default": {"description": "Problem", "content": {"application/problem+json": {"schema": STRING}}},
                    },
                },
                "post": {
                    "operationId": "create",
                    "requestBody": {"required": False, "content": {"application/json": {"schema": {"$ref": "#/components/schemas/New"}}}},
                    "responses": {"201": {"description": "Created", "content": {"application/json": {"schema": ref}}}},
                },
            }
        },
    }


def edit(doc: dict[str, Any], path: str, value: Any = None) -> dict[str, Any]:
    """Set the value at a path like paths|/items|get; None removes it."""
    keys = path.split("|")
    at: Any = doc
    for key in keys[:-1]:
        at = at[int(key)] if isinstance(at, list) else at[key]
    last: Any = int(keys[-1]) if isinstance(at, list) else keys[-1]
    if value is None:
        del at[last]
    else:
        at[last] = value
    return doc


GET, POST = "paths|/items|get|", "paths|/items|post|"
LIMIT = {"name": "limit", "in": "query", "schema": {"type": "integer", "maximum": 200}}
OPENAPI_BREAKS: dict[str, tuple[str, Any, str]] = {
    "path removed": ("paths|/items", None, "#/paths/~1items: the path was removed"),
    "operation removed": ("paths|/items|post", None, "#/paths/~1items/post: the operation was removed"),
    "operation renamed": (GET + "operationId", "all", "operationId"),
    "parameter removed": (GET + "parameters|0", None, "query:limit: the parameter was removed"),
    "parameter required": (GET + "parameters|0", LIMIT | {"required": True}, "query:limit: the parameter is now required"),
    "parameter bound": (GET + "parameters|0|schema|maximum", 100, "query:limit/schema: input: "),
    "parameter style": (GET + "parameters|0|style", "form", "style"),
    "required parameter added": (GET + "parameters", [LIMIT, {"name": "q", "in": "query", "required": True, "schema": STRING}], "query:q: "),
    "body removed": (POST + "requestBody", None, "the request body was removed"),
    "body required": (POST + "requestBody|required", True, "the request body is now required"),
    "body type removed": (POST + "requestBody|content", {"text/plain": {}}, "application~1json: the content type was removed"),
    "body property required": ("components|schemas|New|required", ["n"], '#/components/schemas/New: input: property "n" is now required'),
    "status removed": (GET + "responses|200", None, "200: the response was removed"),
    "status added": (POST + "responses|202", {"description": "Accepted"}, "202: the response is new"),
    "response property removed": ("components|schemas|Item|properties|n", None, '#/components/schemas/Item: output: property "n" was removed'),
    "response type added": (GET + "responses|200|content|text/csv", {}, "text~1csv"),
    "response header removed": (GET + "responses|200|headers|X-A", None, "x-a: the header was removed"),
    "response header optional": (GET + "responses|200|headers|X-A|required", False, "x-a: the header is no longer always present"),
    "unused component removed": ("components|schemas|Unused", None, "#/components/schemas/Unused: the schema was removed"),
    "unused component changed": ("components|schemas|Unused|properties|u", {"type": "null"}, "#/components/schemas/Unused: the schema changed"),
    "security added": (GET + "security", [{"bearer": ["admin"]}], "security"),
    "security scheme changed": ("components|securitySchemes|bearer|scheme", "basic", "bearer"),
    "callbacks": (POST + "callbacks", {"x": {}}, "callbacks"),
    "servers": ("servers", [{"url": "/v2"}], "servers"),
    "openapi version": ("openapi", "3.2.0", "openapi"),
    "path extension": ("paths|/items|x-internal", True, "x-internal"),
}


@pytest.mark.parametrize("name", OPENAPI_BREAKS)
def test_openapi_breaks(name: str) -> None:
    path, value, text = OPENAPI_BREAKS[name]
    findings = [str(f) for f in cc.compare_openapi(FILE, api(), edit(api(), path, value))]
    assert findings and any(text in f for f in findings), findings


OPENAPI_ADDITIONS: dict[str, tuple[str, Any]] = {
    "path": ("paths|/more", {"get": {"operationId": "more", "responses": {}}}),
    "operation": ("paths|/items|delete", {"operationId": "drop", "responses": {}}),
    "optional parameter": (GET + "parameters", [LIMIT, {"name": "q", "in": "query", "schema": STRING}]),
    "wider parameter": (GET + "parameters|0|schema|maximum", 500),
    "body type": (POST + "requestBody|content|text/plain", {}),
    "optional body property": ("components|schemas|New|properties|m", STRING),
    "response property": ("components|schemas|Item|properties|m", STRING),
    "response header": (GET + "responses|200|headers|X-B", {"schema": STRING}),
    "described error": (GET + "responses|404", {"content": {"application/problem+json": {"schema": STRING}}}),
    "anonymous access": (GET + "security", []),
    "texts": ("info|version", "2"),
    "component": ("components|schemas|More", STRING),
    "text of an unused component": ("components|schemas|Unused|description", "text"),
}


@pytest.mark.parametrize("name", OPENAPI_ADDITIONS)
def test_openapi_additions_are_compatible(name: str) -> None:
    path, value = OPENAPI_ADDITIONS[name]
    assert cc.compare_openapi(FILE, api(), edit(api(), path, value)) == []


def test_an_operation_that_required_no_credentials_breaks_when_it_does() -> None:
    old = edit(api(), GET + "security", [])
    findings = cc.compare_openapi(FILE, old, api())
    assert [str(f) for f in findings] == [f'{FILE}#/paths/~1items/get/security: credentials that were enough no longer are: [] -> [{{"bearer": []}}]']


def test_a_new_required_body_breaks() -> None:
    old = edit(api(), POST + "requestBody")
    assert cc.compare_openapi(FILE, old, api()) == []
    new = edit(api(), POST + "requestBody|required", True)
    assert ["the request body is new and required" in str(f) for f in cc.compare_openapi(FILE, old, new)] == [True]


def test_referenced_parameters_and_path_level_parameters() -> None:
    old = edit(api(), GET + "parameters", [{"$ref": "#/components/parameters/Limit"}])
    old["components"]["parameters"] = {"Limit": LIMIT}
    new = edit(api(), GET + "parameters")
    new["paths"]["/items"]["parameters"] = [LIMIT]
    new["components"]["parameters"] = {"Limit": LIMIT}
    assert cc.compare_openapi(FILE, old, new) == []


# ---------------------------------------------------------------------------------------------
# MCP


def mcp() -> dict[str, Any]:
    return {
        "description": "d",
        "tools": [
            {"name": "keep", "description": "x", "inputSchema": obj({"id": STRING}, ("id",)), "annotations": {"readOnlyHint": True}},
            {"name": "run", "inputSchema": obj({"id": STRING}), "outputSchema": obj({"state": {"enum": ["a"]}}, ("state",))},
        ],
        "resourceTemplates": [{"name": "r", "uriTemplate": "c://{id}", "mimeType": "text/plain"}],
    }


MCP_BREAKS: dict[str, tuple[str, Any, str]] = {
    "tool removed": ("tools|1", None, "#/tools/run: the tool was removed"),
    "argument required": ("tools|1|inputSchema|required", ["id"], '#/tools/run/inputSchema: input: property "id" is now required'),
    "argument removed": ("tools|0|inputSchema", obj({}), '#/tools/keep/inputSchema: input: property "id" was removed'),
    "result value added": ("tools|1|outputSchema|properties|state", {"enum": ["a", "b"]}, 'output: value "b" is new'),
    "output schema removed": ("tools|1|outputSchema", None, "#/tools/run: the output schema was removed"),
    "hint changed": ("tools|0|annotations|readOnlyHint", False, "annotations"),
    "unknown tool key": ("tools|0|execution", {}, "execution"),
    "template removed": ("resourceTemplates|0", None, "c:~1~1{id}: the resource template was removed"),
    "template type": ("resourceTemplates|0|mimeType", "text/html", "mimeType"),
    "unknown list": ("prompts", [], "prompts"),
}


@pytest.mark.parametrize("name", MCP_BREAKS)
def test_mcp_breaks(name: str) -> None:
    path, value, text = MCP_BREAKS[name]
    findings = [str(f) for f in cc.compare_mcp(FILE, mcp(), edit(mcp(), path, value))]
    assert len(findings) == 1 and text in findings[0], findings


def test_mcp_additions_are_compatible() -> None:
    new = edit(mcp(), "tools|0|description", "new text")
    new["tools"].insert(0, {"name": "more", "inputSchema": obj({"id": STRING}, ("id",))})
    new["tools"][1]["outputSchema"] = obj({})
    new["tools"][2]["inputSchema"]["properties"]["extra"] = STRING
    assert cc.compare_mcp(FILE, mcp(), new) == []


# ---------------------------------------------------------------------------------------------
# Files, accepted breaks and the base revision


def run_git(root: Path, *args: str) -> str:
    who = ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"]
    return subprocess.run(["git", "-C", str(root), *who, *args], check=True, capture_output=True, text=True).stdout.strip()


def put(root: Path, rel: str, doc: Any) -> None:
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(doc), encoding="utf-8")


def accept(root: Path, *entries: Any) -> None:
    put(root, cc.ACCEPTED, {"description": "d", "accepted": list(entries)})


def commit(root: Path) -> str:
    run_git(root, "add", "-A")
    run_git(root, "commit", "-q", "--allow-empty", "-m", "x")
    return run_git(root, "rev-parse", "HEAD")


@pytest.fixture
def repo(tmp_path: Path) -> Path:
    root = tmp_path / "repo"
    root.mkdir()
    run_git(root, "init", "-q", "-b", "main")
    put(root, MAPPING, obj({"a": STRING}))
    put(root, RESULT, obj({"a": STRING}))
    accept(root)
    commit(root)
    return root


def run(root: Path, capsys: pytest.CaptureFixture[str], *args: str) -> tuple[int, str]:
    code = cc.main(["--root", str(root), *args])
    out = capsys.readouterr()
    return code, out.out + out.err


NARROWED = obj({"a": {"type": "null"}})
BREAK = f"{MAPPING}#/properties/a: input: type string is no longer accepted"


def test_an_unchanged_tree_passes(repo: Path, capsys: pytest.CaptureFixture[str]) -> None:
    code, out = run(repo, capsys, "--base", "HEAD")
    assert code == 0 and "2 contracts" in out


def test_a_break_fails_and_names_the_file_and_path(repo: Path, capsys: pytest.CaptureFixture[str]) -> None:
    put(repo, MAPPING, NARROWED)
    code, out = run(repo, capsys, "--base", "HEAD")
    assert code == 1 and f"BREAKING {BREAK}" in out


def test_a_written_and_read_document_is_both(repo: Path, capsys: pytest.CaptureFixture[str]) -> None:
    put(repo, RESULT, NARROWED)
    code, out = run(repo, capsys, "--base", "HEAD")
    assert code == 1 and "input: type string" in out and "output: type null" in out


def test_a_removed_contract_file_is_breaking(repo: Path, capsys: pytest.CaptureFixture[str]) -> None:
    (repo / MAPPING).unlink()
    code, out = run(repo, capsys, "--base", "HEAD")
    assert code == 1 and f"BREAKING {MAPPING}#: the contract file was removed" in out


def test_a_new_contract_file_needs_a_direction(repo: Path, capsys: pytest.CaptureFixture[str]) -> None:
    put(repo, "schemas/loss/loss-policy.v1.json", STRING)
    assert run(repo, capsys, "--base", "HEAD")[0] == 0
    put(repo, "schemas/new/new.v1.json", STRING)
    code, out = run(repo, capsys, "--base", "HEAD")
    assert code == 1 and "REVIEW schemas/new/new.v1.json#: " in out


def test_an_accepted_break_passes(repo: Path, capsys: pytest.CaptureFixture[str]) -> None:
    put(repo, MAPPING, NARROWED)
    accept(repo, {"finding": BREAK, "reason": "never released"})
    code, out = run(repo, capsys, "--base", "HEAD")
    assert code == 0 and f"ACCEPTED {BREAK} (never released)" in out


def test_an_accepted_break_covers_only_its_own_finding(repo: Path, capsys: pytest.CaptureFixture[str]) -> None:
    put(repo, MAPPING, NARROWED | {"required": ["a"]})
    accept(repo, {"finding": BREAK, "reason": "never released"})
    code, out = run(repo, capsys, "--base", "HEAD")
    assert code == 1 and 'property "a" is now required' in out


def test_an_unused_accepted_break_fails(repo: Path, capsys: pytest.CaptureFixture[str]) -> None:
    accept(repo, {"finding": BREAK, "reason": "never released"})
    code, out = run(repo, capsys, "--base", "HEAD")
    assert code == 1 and "UNUSED" in out and BREAK in out


@pytest.mark.parametrize(
    "entries",
    [
        [{"finding": BREAK}],
        [{"finding": BREAK, "reason": " "}],
        [{"finding": BREAK, "reason": "r", "until": "x"}],
        [{"finding": BREAK, "reason": "r"}, {"finding": BREAK, "reason": "s"}],
        ["text"],
    ],
)
def test_an_invalid_list_of_accepted_breaks_fails(repo: Path, capsys: pytest.CaptureFixture[str], entries: list[Any]) -> None:
    put(repo, MAPPING, NARROWED)
    accept(repo, *entries)
    code, out = run(repo, capsys, "--base", "HEAD")
    assert code == 2 and cc.ACCEPTED in out


def test_a_missing_list_of_accepted_breaks_fails(repo: Path, capsys: pytest.CaptureFixture[str]) -> None:
    (repo / cc.ACCEPTED).unlink()
    assert run(repo, capsys, "--base", "HEAD")[0] == 2


def test_the_default_base_is_the_merge_base_with_main(repo: Path, capsys: pytest.CaptureFixture[str]) -> None:
    run_git(repo, "checkout", "-q", "-b", "feature")
    put(repo, MAPPING, NARROWED)
    commit(repo)
    run_git(repo, "checkout", "-q", "main")
    put(repo, RESULT, obj({"a": STRING, "b": STRING}))
    run_git(repo, "update-ref", "refs/remotes/origin/main", commit(repo))
    run_git(repo, "checkout", "-q", "feature")
    code, out = run(repo, capsys)
    assert code == 1 and BREAK in out and RESULT not in out
    assert run(repo, capsys, "--main", "main")[0] == 1


def test_the_latest_release_tag_is_the_base(repo: Path, capsys: pytest.CaptureFixture[str]) -> None:
    run_git(repo, "tag", "v0.9.0")
    put(repo, MAPPING, obj({"a": STRING, "b": STRING}))
    commit(repo)
    run_git(repo, "tag", "v0.10.0")
    run_git(repo, "tag", "v0.11.0-rc.1")
    run_git(repo, "tag", "vault")
    put(repo, MAPPING, NARROWED)
    commit(repo)
    code, out = run(repo, capsys, "--main", "HEAD")
    assert code == 1 and "release v0.10.0" in out and 'property "b" was removed' in out


@pytest.mark.parametrize("args", [("--base", "gone"), ("--base", ""), ("--base", "0" * 40), ("--main", ""), ("--main", "0" * 40), ()])
def test_a_base_that_cannot_be_resolved_fails(repo: Path, capsys: pytest.CaptureFixture[str], args: tuple[str, ...]) -> None:
    code, out = run(repo, capsys, *args)
    assert code == 2 and "ERROR" in out


def test_a_shallow_clone_fails_without_an_explicit_base(repo: Path, tmp_path: Path, capsys: pytest.CaptureFixture[str]) -> None:
    commit(repo)
    clone = tmp_path / "clone"
    run_git(tmp_path, "clone", "-q", "--depth", "1", repo.as_uri(), str(clone))
    code, out = run(clone, capsys)
    assert code == 2 and "shallow" in out


def test_a_base_without_contracts_fails(repo: Path, capsys: pytest.CaptureFixture[str]) -> None:
    run_git(repo, "rm", "-rq", "--cached", "schemas")
    run_git(repo, "commit", "-q", "-m", "x")
    code, out = run(repo, capsys, "--base", "HEAD")
    assert code == 2 and "no contracts" in out


@pytest.mark.parametrize("text", ["{", '{"a": 1, "a": 2}'])
def test_a_contract_that_is_not_valid_json_fails(repo: Path, capsys: pytest.CaptureFixture[str], text: str) -> None:
    (repo / MAPPING).write_text(text, encoding="utf-8")
    code, out = run(repo, capsys, "--base", "HEAD")
    assert code == 2 and MAPPING in out


def test_the_published_contracts_equal_themselves() -> None:
    files = cc.working_tree(cc.ROOT)
    assert set(files) == set(cc.CONTRACTS)
    assert cc.compare(files, files) == []
    # The same through every rule instead of the comparison of equal texts.
    noted = {name: json.dumps(annotate(json.loads(text))).encode() for name, text in files.items()}
    assert cc.compare(files, noted) == []


def annotate(node: Any) -> Any:
    """A new $comment in every schema that has a type."""
    if isinstance(node, list):
        return [annotate(x) for x in node]
    if not isinstance(node, dict):
        return node
    out = {k: annotate(v) for k, v in node.items()}
    return out | {"$comment": "x"} if isinstance(node.get("type"), str | list) and "scheme" not in node else out
