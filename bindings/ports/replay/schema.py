"""JSON Schema normaliser behind the `schema-cosmetic` rule.

Two schemas are cosmetically different only when their normal forms are identical. The normal
form keeps everything a validator or a model reads (types, required sets, enums, defaults,
descriptions, constraints) and removes only spelling:

- local `$ref`s are inlined and `$defs` / `definitions` dropped, so naming and inlining of
  definitions does not matter (a recursive reference becomes `{"$recursive": <depth>}`);
- `$schema` is dropped;
- a `title` is dropped when it was generated from the name it sits under: the root title, the
  title of an inlined definition, and a property title equal to its key modulo case and separators.
  Any other title was written by a person and stays;
- `additionalProperties: false` (and `true`, which is the default) is dropped;
- `required` is sorted and de-duplicated; empty `required` and empty `properties` are dropped;
- `anyOf` / `oneOf` branches are sorted; an `anyOf` of bare `{"type": T}` branches becomes a
  `type` list; a `type` list is sorted and a one-element list becomes a scalar.
"""

import json
import re

_MAPS = ("properties", "patternProperties", "dependentSchemas")
_SUBSCHEMAS = ("items", "additionalProperties", "not", "if", "then", "else", "contains",
               "propertyNames", "unevaluatedItems", "unevaluatedProperties", "additionalItems")
_LISTS = ("anyOf", "oneOf", "allOf", "prefixItems")


def _squash(text):
    return re.sub(r"[^a-z0-9]", "", str(text).lower())


def _canon(value):
    return json.dumps(value, sort_keys=True, ensure_ascii=False)


def _lookup(root, ref):
    target = root
    for part in ref[1:].split("/"):
        if not part:
            continue
        part = part.replace("~1", "/").replace("~0", "~")
        if not isinstance(target, dict) or part not in target:
            return None
        target = target[part]
    return target


def normalise_schema(schema):
    """Return the normal form of a JSON Schema (see module docstring)."""
    return _norm(schema, schema, prop_name=None, generated_title=True, stack=())


def _norm(node, root, prop_name, generated_title, stack):
    if not isinstance(node, dict):
        return node
    ref = node.get("$ref")
    if isinstance(ref, str) and ref.startswith("#"):
        if ref in stack:
            return {"$recursive": len(stack) - stack.index(ref)}
        target = _lookup(root, ref)
        if isinstance(target, dict):
            siblings = {k: v for k, v in node.items() if k != "$ref"}
            # Model titles come from the class name, which is exactly what `$defs` naming is.
            target = {k: v for k, v in target.items() if k != "title"}
            return _norm({**target, **siblings}, root, prop_name, generated_title, (*stack, ref))
    out = {}
    for key, value in node.items():
        if key in ("$schema", "$defs", "definitions", "$id", "$comment"):
            continue
        if key == "title":
            if generated_title or (prop_name is not None and _squash(value) == _squash(prop_name)):
                continue
            out[key] = value
        elif key == "additionalProperties" and isinstance(value, bool):
            continue
        elif key == "required" and isinstance(value, list):
            names = sorted({v for v in value if isinstance(v, str)})
            if names:
                out[key] = names
        elif key in _MAPS and isinstance(value, dict):
            mapped = {name: _norm(sub, root, name, False, stack) for name, sub in value.items()}
            if mapped or key != "properties":
                out[key] = mapped
        elif key in _SUBSCHEMAS:
            out[key] = _norm(value, root, None, False, stack)
        elif key in _LISTS and isinstance(value, list):
            branches = [_norm(sub, root, prop_name if key != "prefixItems" else None, False, stack)
                        for sub in value]
            out[key] = branches if key in ("allOf", "prefixItems") else sorted(branches, key=_canon)
        elif key == "type" and isinstance(value, list):
            kinds = sorted(set(value))
            out[key] = kinds[0] if len(kinds) == 1 else kinds
        else:
            out[key] = value  # enum, const, default, description, constraints: data, compared exactly
    branches = out.get("anyOf")
    if isinstance(branches, list) and "type" not in out and branches and all(
            isinstance(b, dict) and set(b) == {"type"} and isinstance(b["type"], str) for b in branches):
        kinds = sorted({b["type"] for b in branches})
        out["type"] = kinds[0] if len(kinds) == 1 else kinds
        del out["anyOf"]
    return out
