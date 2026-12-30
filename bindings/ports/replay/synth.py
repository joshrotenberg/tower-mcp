"""Argument synthesis from JSON Schema.

Used when the porter's cases.json has nothing for a tool, and to build the invalid calls.
Everything here is deterministic: the same schema always yields the same arguments.
"""

import copy
import json
import math
import re

# A URL argument must not make a server under test contact anyone: port 9 (discard) on the
# loopback interface is refused at once and never leaves the machine. Cases that need a page to
# fetch are written by hand against a local fixture.
LOCAL_URL = "http://127.0.0.1:9/replay"

_FORMATS = {
    "date-time": "2024-01-15T10:30:00Z",
    "date": "2024-01-15",
    "time": "10:30:00",
    "duration": "PT1H",
    "email": "replay@example.com",
    "idn-email": "replay@example.com",
    "hostname": "localhost",
    "ipv4": "192.0.2.1",
    "ipv6": "2001:db8::1",
    "uri": LOCAL_URL,
    "uri-reference": LOCAL_URL,
    "url": LOCAL_URL,
    "iri": LOCAL_URL,
    "uuid": "00000000-0000-4000-8000-000000000001",
    "regex": "replay.*",
    "json-pointer": "/replay",
    "path": "${FIXTURE}",
    "file-path": "${FIXTURE}/replay.txt",
    "directory-path": "${FIXTURE}",
    "byte": "cmVwbGF5",
    "binary": "cmVwbGF5",
}

# A value of a JSON type that no lenient validator (pydantic lax mode, zod coerce) turns into `kind`.
_WRONG = {
    "string": {"replay": "wrong-type"},
    "integer": "not-a-number",
    "number": "not-a-number",
    "boolean": "not-a-boolean",
    "array": "not-an-array",
    "object": "not-an-object",
    "null": "not-null",
}


def _resolve(schema, root, seen=()):
    """Follow local $refs and pick the first non-null branch of anyOf/oneOf; merge allOf."""
    if not isinstance(schema, dict):
        return {}
    for _ in range(32):
        ref = schema.get("$ref")
        if not isinstance(ref, str) or not ref.startswith("#") or ref in seen:
            break
        target = root
        for part in ref[1:].split("/"):
            if part:
                part = part.replace("~1", "/").replace("~0", "~")
                target = target.get(part, {}) if isinstance(target, dict) else {}
        seen = (*seen, ref)
        schema = {**target, **{k: v for k, v in schema.items() if k != "$ref"}}
    if isinstance(schema.get("allOf"), list):
        merged = {k: v for k, v in schema.items() if k != "allOf"}
        for part in schema["allOf"]:
            part = _resolve(part, root, seen)
            for key, value in part.items():
                if key == "properties":
                    merged["properties"] = {**merged.get("properties", {}), **value}
                elif key == "required":
                    merged["required"] = list(dict.fromkeys([*merged.get("required", []), *value]))
                else:
                    merged.setdefault(key, value)
        schema = merged
    for key in ("anyOf", "oneOf"):
        branches = schema.get(key)
        if isinstance(branches, list) and branches and "type" not in schema and "enum" not in schema:
            resolved = [_resolve(b, root, seen) for b in branches]
            pick = next((b for b in resolved if b.get("type") != "null"), resolved[0])
            return {**{k: v for k, v in schema.items() if k not in ("anyOf", "oneOf")}, **pick}
    return schema


def _type_of(schema):
    kind = schema.get("type")
    if isinstance(kind, list):
        kind = next((t for t in kind if t != "null"), kind[0] if kind else None)
    if kind is None:
        if "properties" in schema or "required" in schema:
            return "object"
        if "items" in schema or "prefixItems" in schema:
            return "array"
        if "enum" in schema and schema["enum"]:
            value = schema["enum"][0]
            return {bool: "boolean", int: "integer", float: "number", str: "string",
                    list: "array", dict: "object", type(None): "null"}[type(value)]
    return kind


def _number(schema, integer):
    lo, hi = schema.get("minimum"), schema.get("maximum")
    xlo, xhi = schema.get("exclusiveMinimum"), schema.get("exclusiveMaximum")
    step = 1 if integer else 0.5
    if isinstance(xlo, (int, float)) and not isinstance(xlo, bool):
        lo = xlo + step if lo is None else max(lo, xlo + step)
    if isinstance(xhi, (int, float)) and not isinstance(xhi, bool):
        hi = xhi - step if hi is None else min(hi, xhi - step)
    value = 1 if integer else 1.5
    if lo is not None and value < lo:
        value = lo
    if hi is not None and value > hi:
        value = hi
    multiple = schema.get("multipleOf")
    if isinstance(multiple, (int, float)) and multiple:
        value = multiple * max(1, round(value / multiple))
        if hi is not None and value > hi:
            value -= multiple
    if integer:
        up = math.ceil(value)
        value = up if hi is None or up <= hi else math.floor(value)
    return value


def _string(schema, name):
    fmt = schema.get("format")
    if fmt in _FORMATS:
        return _FORMATS[fmt]
    value = "replay"
    low = (name or "").lower()
    # Property names are the only hint a schema gives about what a bare string means.
    if low in ("url", "uri", "link", "href") or low.endswith(("_url", "_uri", "url")):
        value = LOCAL_URL
    elif low in ("email", "mail") or low.endswith("email"):
        value = "replay@example.com"
    elif low in ("path", "file", "filepath", "file_path", "filename", "dir", "directory", "folder") \
            or low.endswith(("_path", "path", "_dir", "_file")):
        value = "${FIXTURE}" if "dir" in low or "folder" in low else "${FIXTURE}/replay.txt"
    elif low in ("date",) or low.endswith("_date"):
        value = "2024-01-15"
    min_len, max_len = schema.get("minLength"), schema.get("maxLength")
    if isinstance(min_len, int) and len(value) < min_len:
        value = (value * (min_len // len(value) + 1))[:min_len]
    if isinstance(max_len, int) and len(value) > max_len:
        value = value[:max_len]
    return value


def synth(schema, root=None, everything=False, name=None, depth=0):
    """A value that satisfies `schema`. `everything` also fills optional properties."""
    root = schema if root is None else root
    schema = _resolve(schema, root)
    if "const" in schema:
        return copy.deepcopy(schema["const"])
    if isinstance(schema.get("enum"), list) and schema["enum"]:
        return copy.deepcopy(schema["enum"][0])
    if "default" in schema and schema["default"] is not None:
        return copy.deepcopy(schema["default"])
    if isinstance(schema.get("examples"), list) and schema["examples"]:
        return copy.deepcopy(schema["examples"][0])
    kind = _type_of(schema)
    if kind == "object":
        props = schema.get("properties") if isinstance(schema.get("properties"), dict) else {}
        required = [r for r in schema.get("required", []) if isinstance(r, str)]
        out = {}
        if depth >= 8:
            return out  # a schema that requires itself has no finite value; stop here
        for key in props:
            if key in required or (everything and depth < 4):
                out[key] = synth(props[key], root, everything, key, depth + 1)
        for key in required:
            out.setdefault(key, "replay")
        return out
    if kind == "array":
        count = max(1, schema.get("minItems", 1) if isinstance(schema.get("minItems"), int) else 1)
        prefix = schema.get("prefixItems")
        if isinstance(prefix, list) and prefix:
            return [synth(p, root, everything, name, depth + 1) for p in prefix]
        items = schema.get("items") if isinstance(schema.get("items"), dict) else {"type": "string"}
        if depth >= 6:
            return []
        return [synth(items, root, everything, name, depth + 1) for _ in range(count)]
    if kind == "integer":
        return _number(schema, True)
    if kind == "number":
        return _number(schema, False)
    if kind == "boolean":
        return True
    if kind == "null":
        return None
    return _string(schema, name)


def _canon(value):
    return json.dumps(value, sort_keys=True, ensure_ascii=False)


def valid_cases(schema):
    """Auto-generated valid argument sets: required fields only, then every property."""
    schema = schema if isinstance(schema, dict) else {}
    cases, seen = [], set()
    for everything, note in ((False, "auto: required properties only"), (True, "auto: every property")):
        args = synth({**schema, "type": "object"}, schema, everything)
        if not isinstance(args, dict):
            args = {}
        if _canon(args) not in seen:
            seen.add(_canon(args))
            cases.append({"args": args, "note": note})
    return cases


def invalid_cases(schema, base):
    """At least two argument sets that violate `schema`, derived from the valid set `base`.

    Returns [(kind, args, note)]. Kinds: invalid-missing, invalid-type, invalid-extra, invalid-shape.
    """
    schema = schema if isinstance(schema, dict) else {}
    top = _resolve(schema, schema)
    props = top.get("properties") if isinstance(top.get("properties"), dict) else {}
    required = [r for r in top.get("required", []) if isinstance(r, str)]
    full = synth({**schema, "type": "object"}, schema, True)
    full = full if isinstance(full, dict) else {}
    base = copy.deepcopy(base) if isinstance(base, dict) else {}
    out = []

    if required:
        victim = required[0]
        args = {k: v for k, v in base.items() if k != victim}
        for key in required[1:]:
            args.setdefault(key, full.get(key, "replay"))
        out.append(("invalid-missing", args, f"required property {victim!r} left out"))

    typed = []
    for key, sub in props.items():
        kind = _type_of(_resolve(sub, schema))
        if kind in _WRONG:
            typed.append((key not in required, key, kind))
    typed.sort(key=lambda item: item[0])  # required properties first: nothing can default them away
    for _, key, kind in typed[: 1 if required else 2]:
        args = copy.deepcopy(base)
        for req in required:
            args.setdefault(req, full.get(req, "replay"))
        args[key] = copy.deepcopy(_WRONG[kind])
        out.append(("invalid-type", args, f"property {key!r} given {type(_WRONG[kind]).__name__} instead of {kind}"))

    if len(out) < 2:
        args = copy.deepcopy(base)
        args["__replay_unexpected__"] = {"replay": "unexpected-argument"}
        out.append(("invalid-extra", args, "an argument the schema does not declare"))
    if len(out) < 2:
        out.append(("invalid-shape", "not-an-object", "arguments is a string, not an object"))
    return out


_TEMPLATE_VAR = re.compile(r"\{([^}]*)\}")


def expand_template(template, values=None):
    """Fill an RFC 6570 URI template with `replay` (level 1 and the common `{+x}`, `{?a,b}` forms)."""
    values = values or {}

    def fill(match):
        expr = match.group(1)
        op = expr[0] if expr and expr[0] in "+#./;?&" else ""
        names = [n.rstrip("*").split(":")[0] for n in expr[len(op):].split(",") if n]
        vals = [str(values.get(n, "replay")) for n in names]
        if op == "?":
            return "?" + "&".join(f"{n}={v}" for n, v in zip(names, vals))
        if op == "&":
            return "&" + "&".join(f"{n}={v}" for n, v in zip(names, vals))
        if op == ";":
            return "".join(f";{n}={v}" for n, v in zip(names, vals))
        if op in (".", "/"):
            return "".join(op + v for v in vals)
        if op == "#":
            return "#" + ",".join(vals)
        return ",".join(vals)

    return _TEMPLATE_VAR.sub(fill, template)


def template_variables(template):
    """Variable names of a URI template, in order."""
    names = []
    for expr in _TEMPLATE_VAR.findall(template):
        op = expr[0] if expr and expr[0] in "+#./;?&" else ""
        for name in expr[len(op):].split(","):
            name = name.rstrip("*").split(":")[0]
            if name and name not in names:
                names.append(name)
    return names
