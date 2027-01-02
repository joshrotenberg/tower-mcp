"""Output schemas, argument coercion and the conventions of other frameworks.

`Server` itself stays plain. This module is loaded only when a server asks
for one of these features (``Server(output_schemas=True)``,
``Server(coerce_arguments=True)``) or when ``tower_mcp.fastmcp`` or
``tower_mcp.mcpserver`` is imported. Everything a call needs is worked out
once, when the handler is registered: a call runs a prebuilt validator, the
function, and a prebuilt result converter.

pydantic is never imported here. When the user's program has already imported
it (their models, ``Field``), schemas and argument validation are pydantic's
own, so they are exactly what FastMCP or the official SDK would produce.
Otherwise the standard-library generator and coercers below do the same job
for the types the standard library has.
"""

import sys

from . import (Context, McpError, ToolError, _b64, _is_async, _jsonable, _Raw, _signature)
from . import _schema

_NoneType = type(None)
_SCALARS = (str, int, float, bool, _NoneType)
_CONTENT_TYPES = ("text", "image", "audio", "resource", "resource_link")
_MISSING = object()

FLAG_WRAP_TEXT = 1
FLAG_NO_CTX = 2


def _pydantic():
    """pydantic, if the program has already imported it."""
    return sys.modules.get("pydantic")


# ---------------------------------------------------------------------------
# Values to JSON
# ---------------------------------------------------------------------------

def _own_jsonable(obj):
    if isinstance(obj, (bytes, bytearray, memoryview)):
        try:
            return bytes(obj).decode("utf-8")
        except UnicodeDecodeError:
            return _b64(bytes(obj))
    iso = getattr(obj, "isoformat", None)
    if iso is not None:
        text = iso()
        # pydantic writes UTC as "Z".
        return text[:-6] + "Z" if text.endswith("+00:00") and "T" in text else text
    return _jsonable(obj)


def _own_plain(value):
    if value is None or type(value) in (str, int, float, bool):
        return value
    if isinstance(value, dict):
        return {(k if type(k) is str else str(_own_plain(k))): _own_plain(v) for k, v in value.items()}
    if isinstance(value, (list, tuple)):
        return [_own_plain(v) for v in value]
    if isinstance(value, (str, int, float)) and type(value).__mro__[-2].__name__ != "Enum":
        # A subclass that is not an enum (python-pptx's lengths are ints) is its base value.
        return str.__str__(value) if isinstance(value, str) else (int if isinstance(value, int) else float)(value)
    return _own_plain(_own_jsonable(value))


def to_plain(value):
    """Plain JSON types for a handler's return value."""
    if type(value) in _SCALARS:
        return value
    core = sys.modules.get("pydantic_core")
    if core is not None:
        return core.to_jsonable_python(value, fallback=_fallback)
    return _own_plain(value)


def _fallback(obj):
    try:
        return _own_plain(_own_jsonable(obj))
    except TypeError:
        return str(obj)


def json_text(plain, indent=None):
    """JSON text as the frameworks write it. They call `pydantic_core.to_json`
    (no space after `,` and `:`, non-ASCII characters as they are, `indent`
    where a release indents), so when pydantic is loaded the bytes are its
    own; `json.dumps` is told to write the same without it."""
    core = sys.modules.get("pydantic_core")
    if core is not None:
        try:
            return core.to_json(plain, indent=indent, fallback=str).decode()
        except Exception:
            pass
    import json
    separators = (",", ":") if indent is None else (",", ": ")
    text = json.dumps(plain, ensure_ascii=False, separators=separators, indent=indent)
    if "e-" in text or "e+" in text:
        # Perhaps a float Python writes with an exponent: pydantic writes those another way.
        encoder = json.encoder
        text = "".join(encoder._make_iterencode(
            None, str, encoder.py_encode_basestring, None if indent is None else " " * indent, _float_text,
            separators[1], separators[0], False, False, False)(plain, 0))
    return text


def _float_text(value):
    """A float as pydantic's serialiser writes it: like `repr`, but `0.00001` down to five
    decimal places and exponents without padding (`1e-6`, where Python writes `1e-06`)."""
    text = float.__repr__(value)
    if "e" not in text:
        return {"nan": "NaN", "inf": "Infinity", "-inf": "-Infinity"}.get(text, text)
    mantissa, exponent = text.split("e")
    sign, digits = ("-", mantissa[1:]) if mantissa[0] == "-" else ("", mantissa)
    digits, exponent = digits.replace(".", ""), int(exponent)
    if exponent == -5:
        return f"{sign}0.0000{digits}"
    return f"{sign}{digits[0]}{'.' if len(digits) > 1 else ''}{digits[1:]}e{'+' if exponent > 0 else ''}{exponent}"


def json_dumps_text(plain):
    """`json.dumps` with its defaults (", " and ": ", non-ASCII escaped): what
    FastMCP writes for a resource and mcp before 1.10 for everything."""
    import json
    return json.dumps(plain)


def is_content(obj):
    """A content block object: ours (``_content``) or an ``mcp.types`` model."""
    if hasattr(obj, "_content"):
        return True
    return getattr(obj, "type", None) in _CONTENT_TYPES and hasattr(obj, "model_dump")


def block(obj):
    content = getattr(obj, "_content", None)
    if content is not None:
        return content()
    return obj.model_dump(mode="json", by_alias=True, exclude_none=True)


def _whole_result(value):
    """A handler that returned a complete tool result object."""
    whole = getattr(value, "_tool_result", None)
    if whole is not None:
        return whole()
    if hasattr(value, "model_dump") and hasattr(value, "content") and (
            hasattr(value, "isError") or hasattr(value, "is_error") or hasattr(value, "structuredContent")):
        return value.model_dump(mode="json", by_alias=True, exclude_none=True)
    return None


# ---------------------------------------------------------------------------
# Schemas
# ---------------------------------------------------------------------------

def _resolve(schema, defs):
    ref = schema.get("$ref") if isinstance(schema, dict) else None
    if isinstance(ref, str) and ref.startswith("#/$defs/"):
        return defs.get(ref[8:], schema)
    return schema


def is_object_schema(schema):
    schema = _resolve(schema, schema.get("$defs", {}))
    return schema.get("type") == "object" or "properties" in schema


def _keyword_order(node):
    """A schema with its keywords sorted, as pydantic's generator leaves them: names under
    `properties` and `$defs` keep their order, and a `default`, `const`, `enum` or `examples`
    is a value, not a schema."""
    if isinstance(node, list):
        return [_keyword_order(n) for n in node]
    if not isinstance(node, dict):
        return node
    out = {}
    for key in sorted(node):
        value = node[key]
        if key in ("properties", "$defs", "patternProperties") and isinstance(value, dict):
            out[key] = {k: _keyword_order(v) for k, v in value.items()}
        elif key in ("default", "const", "enum", "examples", "required"):
            out[key] = value
        else:
            out[key] = _keyword_order(value)
    return out


def tidy(schema, inline=True, titles=True):
    """Drop generated titles (unless `titles` is False) and, where nothing is
    recursive, inline ``$defs``."""
    defs = schema.get("$defs") or {}

    def walk(node, stack):
        if isinstance(node, list):
            return [walk(n, stack) for n in node]
        if not isinstance(node, dict):
            return node
        ref = node.get("$ref")
        if inline and isinstance(ref, str) and ref.startswith("#/$defs/") and ref[8:] in defs:
            name = ref[8:]
            if name in stack:
                recursive.add(name)
                return dict(node)
            target = walk(defs[name], stack + (name,))
            if isinstance(target, dict):
                target = {k: v for k, v in target.items() if k != "title"}
                target.update({k: walk(v, stack) for k, v in node.items() if k != "$ref"})
            return target
        out = {}
        for key, value in node.items():
            if key == "$defs":
                continue
            if key == "title" and isinstance(value, str) and titles:
                continue
            if key in ("properties", "$defs", "patternProperties") and isinstance(value, dict):
                # Keys here are names, not keywords: a property called "title" stays.
                out[key] = {k: walk(v, stack) for k, v in value.items()}
            else:
                out[key] = walk(value, stack)
        return out

    recursive = set()
    out = walk(schema, ())
    if defs and (recursive or not inline):
        keep = recursive if inline else set(defs)
        out["$defs"] = {name: walk(defs[name], (name,)) for name in defs if name in keep}
    return out


def _has(tp, test, seen=None):
    """Whether `test` holds for `tp` or a type inside it (unions, Annotated, containers)."""
    if test(tp):
        return True
    for arg in getattr(tp, "__args__", None) or ():
        if arg is not Ellipsis and _has(arg, test):
            return True
    return False


def _strip_annotated(tp):
    while hasattr(tp, "__metadata__"):
        tp = tp.__args__[0] if getattr(tp, "__args__", None) else tp.__origin__
    return tp


def _is_any(tp):
    return tp is object or getattr(tp, "_name", None) == "Any" or \
        (getattr(tp, "__name__", None) == "Any" and getattr(tp, "__module__", "") == "typing")


def _content_type(tp):
    if not isinstance(tp, type):
        return False
    if hasattr(tp, "_content") or hasattr(tp, "_tool_result"):
        return True
    return tp.__name__ in ("TextContent", "ImageContent", "AudioContent", "EmbeddedResource",
                           "ResourceLink", "CallToolResult", "ToolResult", "InputRequiredResult")


def type_schema(tp, mode="validation"):
    """The JSON Schema of one annotation, or None if it has none."""
    pyd = _pydantic()
    if pyd is not None:
        try:
            return pyd.TypeAdapter(tp).json_schema(mode=mode)
        except Exception:
            return None
    defs = {}
    try:
        out = dict(_schema.schema_for(tp, defs, mode))
    except Exception:
        return None
    if defs:
        out["$defs"] = defs
    return out


def wrap_schema(base):
    # Keys in the order pydantic writes them: a server that prints its own tool
    # definitions as JSON text (a tool search) then prints the same text.
    out = {"$defs": base["$defs"]} if base.get("$defs") else {}
    out.update(properties={"result": {k: v for k, v in base.items() if k != "$defs"}},
               required=["result"], type="object")
    return out


# ---------------------------------------------------------------------------
# Arguments: schema and validation
# ---------------------------------------------------------------------------

class Invalid(Exception):
    """An argument that does not fit its parameter.

    `errors` lists every problem as `(location, message, kind, value)`, where
    `kind` is the name pydantic gives that error, so a framework's conventions
    can word the refusal as pydantic does (`pydantic_wording`). None when some
    problem has no such name; the text of the exception is then all there is."""

    errors = None


def _fail(message, kind=None, value=None, wording=None):
    e = Invalid(message)
    if kind is not None:
        e.errors = [((), wording or message, kind, value)]
    raise e


def _nested(found, text):
    """The `Invalid` for the problems `found` inside a value: (key, Invalid) pairs."""
    e = Invalid(text)
    if all(inner.errors is not None for _, inner in found):
        e.errors = [((key,) + loc, message, kind, value)
                    for key, inner in found for loc, message, kind, value in inner.errors]
    return e


_installed_cache = {}


def installed_version(dist):
    """Version of an installed distribution, read from the name of its
    `.dist-info` directory: nothing is imported, not the distribution and not
    `importlib.metadata`. None when it is not installed."""
    if dist not in _installed_cache:
        import os
        found, prefix = None, dist + "-"
        for path in sys.path:
            try:
                names = os.listdir(path or ".")
            except OSError:
                continue
            found = next((n[len(prefix):-10] for n in names
                          if n.startswith(prefix) and n.endswith(".dist-info")), None)
            if found:
                break
        _installed_cache[dist] = found
    return _installed_cache[dist]


def _short_repr(value):
    text = repr(value)
    return text if len(text) <= 50 else f"{text[:25]}...{text[-24:]}"


def pydantic_wording(exc, title, hide_input=False, missing=("Missing required argument", "missing_argument")):
    """The text pydantic's `ValidationError` has for the problems in `exc`, for a
    server that did not load pydantic itself (FastMCP and the SDK validate every
    call with it, and a client sees that text). None when the problems have no
    pydantic name, or pydantic is not installed, so there is no version to cite."""
    errors = exc.errors
    if not errors:
        return None
    pyd = sys.modules.get("pydantic")
    version = getattr(pyd, "VERSION", None) or installed_version("pydantic")
    if not version:
        return None
    docs = "https://errors.pydantic.dev/" + ".".join(version.split(".")[:2]) + "/v/"
    lines = [f"{len(errors)} validation error{'' if len(errors) == 1 else 's'} for {title}"]
    for loc, message, kind, value in errors:
        if kind == "missing":
            message, kind = missing
        shown = "" if hide_input else f", input_value={_short_repr(value)}, input_type={type(value).__name__}"
        lines.append(".".join(str(part) for part in loc))
        lines.append(f"  {message} [type={kind}{shown}]")
        lines.append(f"    For further information visit {docs}{kind}")
    return "\n".join(lines)


def _c_str(v):
    if type(v) is str:
        return v
    if isinstance(v, str):
        return str(v)
    _fail("Input should be a valid string", "string_type", v)


def _c_int(v):
    t = type(v)
    if t is int:
        return v
    if t is bool:
        return int(v)
    if t is float:
        if v == v and v not in (float("inf"), float("-inf")) and v == int(v):
            return int(v)
        if v != v or v in (float("inf"), float("-inf")):
            _fail("Input should be a finite number", "finite_number", v)
        _fail("Input should be a valid integer, got a number with a fractional part", "int_from_float", v)
    if t is str:
        try:
            return int(v.strip())
        except ValueError:
            try:
                f = float(v)
                if f == int(f):
                    return int(f)
            except (ValueError, OverflowError):
                pass
            _fail("Input should be a valid integer, unable to parse string as an integer", "int_parsing", v)
    _fail("Input should be a valid integer", "int_type", v)


def _c_float(v):
    t = type(v)
    if t is float:
        return v
    if t is int or t is bool:
        return float(v)
    if t is str:
        try:
            return float(v)
        except ValueError:
            _fail("Input should be a valid number, unable to parse string as a number", "float_parsing", v)
    _fail("Input should be a valid number", "float_type", v)


_TRUE = frozenset(("1", "true", "t", "yes", "y", "on"))
_FALSE = frozenset(("0", "false", "f", "no", "n", "off"))


def _c_bool(v):
    t = type(v)
    if t is bool:
        return v
    if t is str:
        low = v.lower()
        if low in _TRUE:
            return True
        if low in _FALSE:
            return False
    elif t in (int, float) and v in (0, 1):
        return bool(v)
    if t is str or t is int:
        _fail("Input should be a valid boolean", "bool_parsing", v,
              "Input should be a valid boolean, unable to interpret input")
    _fail("Input should be a valid boolean", "bool_type", v)


def _c_none(v):
    if v is None:
        return None
    _fail("Input should be None", "none_required", v)


def _c_bytes(v):
    if isinstance(v, str):
        return v.encode("utf-8")
    if isinstance(v, (bytes, bytearray)):
        return bytes(v)
    _fail("Input should be a valid bytes")


_BASIC = {str: _c_str, int: _c_int, float: _c_float, bool: _c_bool, bytes: _c_bytes, _NoneType: _c_none}
_JSON_TYPE = {str: (str,), int: (int,), float: (float, int), bool: (bool,), _NoneType: (_NoneType,)}


def _from_text(tp, what):
    def convert(v):
        if isinstance(v, tp):
            return v
        try:
            if tp.__name__ in ("datetime", "date", "time"):
                if isinstance(v, str):
                    value = tp.fromisoformat(v.replace("Z", "+00:00") if v.endswith("Z") else v)
                elif tp.__name__ != "time" and type(v) in (int, float):
                    import datetime
                    value = datetime.datetime.fromtimestamp(v, datetime.timezone.utc)
                    value = value if tp.__name__ == "datetime" else value.date()
                else:
                    raise ValueError
                return value
            if tp.__name__ == "Decimal" and type(v) in (int, float):
                return tp(str(v))
            if not isinstance(v, str):
                raise ValueError
            return tp(v)
        except Exception:
            _fail(f"Input should be a valid {what}")
    return convert


def _one_of(values):
    """`'a'`, `'a' or 'b'`, `'a', 'b' or 3`: how pydantic lists what is allowed."""
    shown = [repr(v) for v in values]
    return shown[0] if len(shown) == 1 else ", ".join(shown[:-1]) + " or " + shown[-1]


def _each(items, convert):
    """Every item that does not convert, as one `Invalid` (pydantic names them all, by index or key)."""
    found = []
    for key, x in items:
        try:
            convert(x)
        except Invalid as e:
            found.append((key, e))
    return _nested(found, str(found[0][1]))


_LABELS = {str: "str", int: "int", float: "float", bool: "bool", bytes: "bytes"}


def _union_label(tp):
    """What pydantic calls a member of a union in an error's location (`x.str`,
    `x.list[str]`), for the plain cases; None when this does not know."""
    label = _LABELS.get(tp)
    if label is not None:
        return label
    if _is_any(tp):
        return "any"
    origin, args = getattr(tp, "__origin__", None), getattr(tp, "__args__", ()) or ()
    if tp is list or origin is list:
        inner = _union_label(args[0]) if args else "any"
        return inner and f"list[{inner}]"
    if tp is dict or origin is dict:
        inner = [_union_label(a) for a in args] if args else ["any", "any"]
        return all(inner) and f"dict[{','.join(inner)}]" or None
    return None


def coercer(tp):
    """A function that turns a JSON value into an instance of `tp` (or raises
    `Invalid`), or None when any value is acceptable as it is."""
    if tp is None:
        return _c_none
    basic = _BASIC.get(tp)
    if basic is not None:
        return basic
    if isinstance(tp, str) or _is_any(tp):
        return None
    if hasattr(tp, "__metadata__"):
        return coercer(_strip_annotated(tp))
    origin = getattr(tp, "__origin__", None)
    args = getattr(tp, "__args__", ()) or ()
    if _schema._is_union(tp):
        options = [(a, coercer(a)) for a in args]
        if any(c is None for _, c in options):
            return None
        exact = [(_JSON_TYPE.get(a, ()), c) for a, c in options]

        def union(v):
            t = type(v)
            for kinds, c in exact:
                if t in kinds and not (t is bool and bool not in kinds):
                    return c(v)
            found = []
            for a, c in options:
                try:
                    return c(v)
                except Invalid as e:
                    if a is not _NoneType and a is not None:
                        found.append((a, e))
            if len(found) == 1:
                # `Optional[X]`: the value is wrong for X, and pydantic says only that.
                raise found[0][1]
            e = Invalid("Input does not match any of the allowed types")
            labels = [_union_label(a) for a, _ in found]
            if found and all(labels):
                e = _nested(list(zip(labels, (inner for _, inner in found))), str(e))
            raise e
        return union
    if getattr(origin, "_name", None) == "Literal" or type(tp).__name__ == "_LiteralGenericAlias":
        allowed = tuple(args)

        def literal(v):
            for a in allowed:
                if a == v and type(a) is type(v):
                    return a
            _fail("Input should be " + _one_of(allowed), "literal_error", v)
        return literal
    base = origin or tp
    if base in (list, set, frozenset, tuple) or getattr(base, "__name__", "") in (
            "Sequence", "Iterable", "Collection", "MutableSequence", "AbstractSet"):
        make = base if base in (set, frozenset, tuple) else list
        fixed = None
        if base is tuple and args and not (len(args) == 2 and args[1] is Ellipsis):
            fixed = [coercer(a) for a in args]
        item = coercer(args[0]) if args and fixed is None else None

        kind = {set: "set", frozenset: "frozenset", tuple: "tuple"}.get(base, "list")

        def sequence(v):
            if not isinstance(v, (list, tuple)):
                _fail("Input should be a valid list", kind + "_type", v, f"Input should be a valid {kind}")
            if fixed is not None:
                if len(v) != len(fixed):
                    _fail(f"Input should have {len(fixed)} items")
                return tuple(x if c is None else c(x) for c, x in zip(fixed, v))
            if item is None:
                return v if make is list and type(v) is list else make(v)
            try:
                return make([item(x) for x in v])
            except Invalid:
                raise _each(enumerate(v), item) from None
        return sequence
    if base is dict or getattr(base, "__name__", "") in ("Mapping", "MutableMapping"):
        value = coercer(args[1]) if len(args) == 2 else None
        key = coercer(args[0]) if len(args) == 2 and args[0] is not str else None

        def mapping(v):
            if type(v) is not dict:
                _fail("Input should be a valid dictionary", "dict_type", v)
            if value is None and key is None:
                return v
            try:
                return {(k if key is None else key(k)): (x if value is None else value(x)) for k, x in v.items()}
            except Invalid:
                if key is None:
                    raise _each(v.items(), value) from None
                raise
        return mapping
    if isinstance(tp, type):
        enum = sys.modules.get("enum")
        if enum is not None and issubclass(tp, enum.Enum):
            def member(v):
                if isinstance(v, tp):
                    return v
                try:
                    return tp(v)
                except ValueError:
                    _fail("Input should be " + _one_of([m.value for m in tp]), "enum", v)
            return member
        if hasattr(tp, "model_validate"):
            def model(v):
                try:
                    return v if isinstance(v, tp) else tp.model_validate(v)
                except Exception as e:
                    _fail(str(e))
            return model
        fields = getattr(tp, "__dataclass_fields__", None)
        if fields is not None:
            import dataclasses
            hints = _schema._hints(tp)
            plan = [(n, coercer(hints.get(n, f.type)),
                     f.default is dataclasses.MISSING and f.default_factory is dataclasses.MISSING)
                    for n, f in fields.items() if f.init]

            def dataclass(v):
                if isinstance(v, tp):
                    return v
                if type(v) is not dict:
                    _fail(f"Input should be a dictionary or an instance of {tp.__name__}")
                kwargs = {}
                for n, c, required in plan:
                    if n in v:
                        kwargs[n] = v[n] if c is None else c(v[n])
                    elif required:
                        _fail(f"{n}: Field required")
                return tp(**kwargs)
            return dataclass
        if hasattr(tp, "__required_keys__"):
            hints = _schema._hints(tp)
            plan = [(n, coercer(h), n in tp.__required_keys__) for n, h in hints.items()]

            def typed_dict(v):
                if type(v) is not dict:
                    _fail("Input should be a valid dictionary")
                out = {}
                for n, c, required in plan:
                    if n in v:
                        out[n] = v[n] if c is None else c(v[n])
                    elif required:
                        _fail(f"{n}: Field required")
                return out
            return typed_dict
        name = tp.__name__
        if name in ("datetime", "date", "time"):
            return _from_text(tp, name)
        if name in ("Path", "PurePath", "PosixPath", "WindowsPath", "UUID", "Decimal"):
            return _from_text(tp, name.lower())
    return None


def _takes_text(tp):
    """Whether a string argument is meant literally (not JSON to be decoded)."""
    tp = _strip_annotated(tp)
    if tp is str or isinstance(tp, str) or _is_any(tp):
        return True
    if _schema._is_union(tp):
        return any(_takes_text(a) for a in tp.__args__)
    if isinstance(tp, type):
        enum = sys.modules.get("enum")
        if enum is not None and issubclass(tp, enum.Enum):
            return True
        return tp.__name__ in ("datetime", "date", "time", "Path", "PurePath", "PosixPath", "UUID",
                               "Decimal", "bytes")
    return getattr(getattr(tp, "__origin__", None), "_name", None) == "Literal"


def _accepts_null(schema, defs, seen=()):
    """Whether a property schema admits null. One that says nothing either
    way does."""
    ref = schema.get("$ref")
    if isinstance(ref, str) and ref.startswith("#/$defs/"):
        name = ref[8:]
        return name in seen or name not in defs or _accepts_null(defs[name], defs, seen + (name,))
    for key in ("anyOf", "oneOf"):
        if key in schema:
            return any(_accepts_null(s, defs, seen) for s in schema[key] if isinstance(s, dict))
    if "enum" in schema:
        return None in schema["enum"]
    if "const" in schema:
        return schema["const"] is None
    kind = schema.get("type")
    if kind is None:
        return "properties" not in schema
    return kind == "null" or isinstance(kind, list) and "null" in kind


class Arguments:
    """A function's parameters: their schema and a validator for a call."""

    __slots__ = ("schema", "validate", "names", "hints", "defaults", "fast")

    def __init__(self, fn, skip, conv, docs=None, name=None):
        names, defaults, hints = _signature(fn)
        self.names = [n for n in names if n not in skip]
        self.hints = hints
        self.defaults = defaults
        self.fast = False
        pyd = _pydantic()
        if pyd is not None and self.names:
            try:
                self._pydantic(pyd, fn, conv, name or fn.__name__)
            except Exception:
                self._own(conv)
        else:
            self._own(conv)
            if pyd is not None and conv.forbid_extra_arguments:
                # No parameters: nothing to convert, but an argument sent all the same is
                # refused in pydantic's words, as for any other tool. Built when it happens.
                own, built, tool = self.validate, [], name or fn.__name__

                def strict(args):
                    if not args:
                        return {}
                    if not built:
                        schema = self.schema
                        try:
                            self._pydantic(pyd, fn, conv, tool)
                            built.append(self.validate)
                        except Exception:
                            built.append(own)
                        self.schema, self.validate = schema, strict
                    return built[0](args)
                self.validate = strict
        props = self.schema.get("properties", {})
        if conv.unannotated_schema is not None:
            for n in self.names:
                if n not in hints and n in props:
                    props[n] = {**conv.unannotated_schema,
                                **({"default": props[n]["default"]} if "default" in props[n] else {})}
        if getattr(conv, "drop_null_defaults", False):
            defs = self.schema.get("$defs") or {}
            for n, prop in props.items():
                if "default" in prop and prop["default"] is None and not _accepts_null(prop, defs):
                    props[n] = {k: v for k, v in prop.items() if k != "default"}
        for n, text in (docs or {}).items():
            if n in props and "description" not in props[n]:
                props[n] = {**props[n], "description": text}
        if conv.parse_json_strings:
            self._parse_json_strings()

    def _annotation(self, name, conv):
        tp = self.hints.get(name, _MISSING)
        if tp is _MISSING:
            return tp
        if conv.string_metadata_is_description and hasattr(tp, "__metadata__"):
            meta = tp.__metadata__
            if len(meta) == 1 and isinstance(meta[0], str):
                pyd = _pydantic()
                if pyd is not None:
                    import typing
                    return typing.Annotated[tp.__args__[0] if tp.__args__ else tp.__origin__,
                                            pyd.Field(description=meta[0])]
        return tp

    def _pydantic(self, pyd, fn, conv, name):
        import inspect
        # Parameters keep the kind the function gives them, so pydantic words a
        # missing one the way it does for the function itself.
        try:
            kinds = {n: p.kind for n, p in inspect.signature(fn, follow_wrapped=False).parameters.items()}
        except (TypeError, ValueError):
            kinds = {}
        keyword_only, optional_seen, parameters = False, False, []
        for n in self.names:
            tp = self._annotation(n, conv)
            if kinds.get(n) is not inspect.Parameter.POSITIONAL_OR_KEYWORD:
                keyword_only = True
            # `a: str = Field(default=None), b: str = Field(description=...)`: Python accepts a
            # required parameter after an optional one when both have a `Field` as default;
            # a positional parameter list cannot say that, a keyword-only one can.
            if n not in self.defaults or _is_required_field(self.defaults[n]):
                keyword_only = keyword_only or optional_seen
            else:
                optional_seen = True
            parameters.append(inspect.Parameter(
                n, inspect.Parameter.KEYWORD_ONLY if keyword_only else inspect.Parameter.POSITIONAL_OR_KEYWORD,
                default=self.defaults.get(n, inspect.Parameter.empty),
                annotation=inspect.Parameter.empty if tp is _MISSING else tp))

        def call(**kwargs):
            return kwargs
        call.__name__ = call.__qualname__ = name
        call.__module__ = getattr(fn, "__module__", __name__)
        call.__signature__ = inspect.Signature(parameters)
        call.__annotations__ = {p.name: p.annotation for p in parameters
                                if p.annotation is not inspect.Parameter.empty}
        adapter = pyd.TypeAdapter(call, config=pyd.ConfigDict(
            arbitrary_types_allowed=True, hide_input_in_errors=conv.hide_input_in_errors))
        self.schema = tidy(adapter.json_schema(), conv.inline_definitions, conv.strip_titles)
        self.schema.setdefault("properties", {})
        validate = adapter.validate_python
        if getattr(conv, "validate_with_pydantic", False):
            # The SDK validates a call with a model that has one field per parameter, so a
            # missing argument reads "Field required", not "Missing required argument".
            model = argument_model(self, getattr(fn, "__name__", name), conv.hide_input_in_errors)
            self.validate = lambda args: model.model_validate(args).model_dump_one_level()
        elif conv.forbid_extra_arguments:
            self.validate = validate
        else:
            known = frozenset(self.names)

            def lenient(args):
                if not args.keys() <= known:
                    args = {k: v for k, v in args.items() if k in known}
                return validate(args)
            self.validate = lenient

    def _own(self, conv):
        defs, props, required, plan = {}, {}, [], []
        for n in self.names:
            tp = self._annotation(n, conv)
            if tp is _MISSING:
                prop, convert = {}, None
            else:
                prop = _schema.schema_for(tp, defs)
                if conv.string_metadata_is_description is False and hasattr(tp, "__metadata__") and \
                        all(isinstance(m, str) for m in tp.__metadata__):
                    prop = {k: v for k, v in prop.items() if k != "description"}
                convert = coercer(tp)
            if n in self.defaults:
                default = _schema.default_value(self.defaults[n])
                if default is not _schema.NO_DEFAULT:
                    prop = {**prop, "default": default}
            else:
                required.append(n)
            props[n] = prop
            plan.append((n, convert, n not in self.defaults))
        self.schema = {"type": "object", "properties": props}
        if required:
            self.schema["required"] = required
        if conv.forbid_extra_arguments:
            self.schema["additionalProperties"] = False
        if defs:
            self.schema["$defs"] = defs
            self.schema = tidy(self.schema, conv.inline_definitions, conv.strip_titles)
        # Keywords in the order pydantic writes them (sorted), as the frameworks' schemas are:
        # a server that prints its own tool definitions as text then prints the same text.
        self.schema = _keyword_order(self.schema)
        forbid = conv.forbid_extra_arguments
        count = len(plan)
        self.fast = not any(c for _, c, _ in plan)

        def validate(args):
            seen, sent = 0, None
            for n, convert, needed in plan:
                if n in args:
                    seen += 1
                    if convert is not None:
                        value = args[n]
                        try:
                            new = convert(value)
                        except Invalid as e:
                            raise refused(args, sent, f"{n}: {e}") from None
                        if new is not value:
                            if sent is None:
                                sent = {}
                            sent[n] = value
                            args[n] = new
                elif needed:
                    raise refused(args, sent, f"{n}: Missing required argument")
            if seen != len(args):
                extra = [k for k in args if k not in known]
                if forbid:
                    raise refused(args, sent, f"{extra[0]}: Unexpected keyword argument")
                for k in extra:
                    del args[k]
            return args

        def refused(args, sent, text):
            """The refusal of a call, naming every problem in it (pydantic reports them all,
            in the order of the parameters). `sent` holds what the client sent for the
            arguments already converted."""
            if sent:
                args.update(sent)
            e, errors = Invalid(text), []
            for n, convert, needed in plan:
                if n not in args:
                    if needed:
                        errors.append(((n,), "Missing required argument", "missing", args))
                elif convert is not None:
                    try:
                        convert(args[n])
                    except Invalid as inner:
                        if inner.errors is None:
                            return e
                        errors.extend(((n,) + loc, m, kind, v) for loc, m, kind, v in inner.errors)
            if forbid:
                errors.extend(((k,), "Unexpected keyword argument", "unexpected_keyword_argument", v)
                              for k, v in args.items() if k not in known)
            e.errors = errors
            return e
        known = frozenset(self.names)
        if count == 0 and not forbid:
            self.validate = lambda args: {}
        else:
            self.validate = validate

    def _parse_json_strings(self):
        """A string given to a parameter that is not text is tried as JSON first
        (clients are known to send lists and objects that way)."""
        targets = frozenset(n for n in self.names if n in self.hints and not _takes_text(self.hints[n]))
        if not targets:
            return
        inner = self.validate

        def validate(args):
            for n in targets:
                v = args.get(n)
                if type(v) is str:
                    import json
                    try:
                        parsed = json.loads(v)
                    except (ValueError, RecursionError):
                        continue
                    if not isinstance(parsed, (str, int, float)):
                        args[n] = parsed
            return inner(args)
        self.validate = validate


# ---------------------------------------------------------------------------
# Docstrings
# ---------------------------------------------------------------------------

_PARAM_SECTIONS = ("args", "arguments", "params", "parameters", "other parameters", "keyword args",
                   "keyword arguments", "other args", "other arguments")
_OTHER_SECTIONS = ("returns", "return", "raises", "raise", "yields", "yield", "examples", "example",
                   "note", "notes", "warning", "warnings", "attributes", "see also", "references",
                   "todo", "tip", "hint", "important", "caution", "danger", "attention", "error",
                   "receives", "warns", "functions", "classes", "modules", "methods", "deprecated")


def clean_doc(fn):
    """The docstring the way `inspect.getdoc` returns it."""
    doc = getattr(fn, "__doc__", None)
    if not isinstance(doc, str) or not doc:
        return None
    lines = doc.expandtabs().split("\n")
    indent = min((len(l) - len(l.lstrip()) for l in lines[1:] if l.strip()), default=0)
    lines = [lines[0].lstrip()] + [l[indent:] for l in lines[1:]]
    while lines and not lines[-1].strip():
        lines.pop()
    while lines and not lines[0].strip():
        lines.pop(0)
    return "\n".join(lines)


def parse_doc(fn):
    """(description, {parameter: description}) from a Google, NumPy or Sphinx
    docstring. The description is the text before the first section."""
    doc = clean_doc(fn)
    if not doc:
        return None, {}
    lines = doc.split("\n")
    params, description, i, structured = {}, [], 0, False
    while i < len(lines):
        line = lines[i]
        stripped = line.strip()
        head = stripped[:-1].lower() if stripped.endswith(":") else None
        numpy = i + 1 < len(lines) and set(lines[i + 1].strip()) == {"-"} and \
            len(lines[i + 1].strip()) >= 3 and stripped.lower() in _PARAM_SECTIONS + _OTHER_SECTIONS
        if stripped.startswith((":param ", ":parameter ", ":arg ", ":argument ")):
            structured = True
            head_, _, text = stripped[1:].partition(":")
            name = head_.split()[-1]
            body = [text.strip()]
            i += 1
            while i < len(lines) and lines[i].strip() and not lines[i].strip().startswith(":"):
                body.append(lines[i].strip())
                i += 1
            params[name] = "\n".join(b for b in body if b)
            continue
        if stripped.startswith((":return", ":rtype", ":raises", ":raise", ":type ")):
            structured = True
            i += 1
            continue
        if (head in _PARAM_SECTIONS or head in _OTHER_SECTIONS) and not line[:1].isspace() or numpy:
            section = stripped.lower() if numpy else head
            i += 2 if numpy else 1
            body = []
            while i < len(lines) and (not lines[i].strip() or lines[i][:1].isspace() or numpy):
                if numpy and i + 1 < len(lines) and set(lines[i + 1].strip()) == {"-"} and lines[i].strip():
                    break
                body.append(lines[i])
                i += 1
            if not any(b.strip() for b in body) and not numpy:
                # "Heading:" with nothing under it is prose (and, like all
                # prose, left out once a section has been read).
                if not structured:
                    description.append(line)
                continue
            structured = True
            if section in _PARAM_SECTIONS:
                _section_params(body, params, numpy)
            continue
        if not structured:
            description.append(line)
        i += 1
    text = "\n".join(description).strip()
    return (text or None), params


def _section_params(body, params, numpy):
    filled = [b for b in body if b.strip()]
    if not filled:
        return
    indent = min(len(b) - len(b.lstrip()) for b in filled)
    name, text = None, []
    for raw in body:
        if not raw.strip():
            if name and text:
                text.append("")
            continue
        line = raw[indent:]
        if not line[:1].isspace():
            if name:
                params[name] = "\n".join(text).strip()
            if numpy:
                name, text = line.split(":")[0].strip(), []
            else:
                head, sep, rest = line.partition(":")
                if not sep:
                    name, text = None, []
                    continue
                name, text = head.split("(")[0].strip().lstrip("*"), [rest.strip()]
        elif name:
            # As griffe (FastMCP's parser): a continuation line loses twice the
            # item indent and keeps the rest; a shallower one loses all of it.
            text.append(raw[indent * 2:].rstrip() if not numpy and indent and raw.startswith(" " * (indent * 2))
                        else line.strip())
    if name:
        params[name] = "\n".join(text).strip()


# ---------------------------------------------------------------------------
# Conventions
# ---------------------------------------------------------------------------

class Conventions:
    """What a `Server` puts on the wire beyond the protocol itself.

    This base is what ``Server(output_schemas=True)`` and
    ``Server(coerce_arguments=True)`` use. The subclasses describe FastMCP and
    the official Python SDK.
    """

    name = "tower-mcp"
    output_schemas = True
    coerce_arguments = True
    forbid_extra_arguments = True
    parse_json_strings = False
    inline_definitions = True
    strip_titles = True
    hide_input_in_errors = False
    unannotated_schema = None
    string_metadata_is_description = True
    auto_title = False
    empty_description = None
    resource_mime = None
    # Spec fields for the engine (see `tower-mcp-host`'s `compat` module).
    engine = {}
    decode_uri_variables = False
    default_transport = "http"
    json_resources = True
    structured_dicts = False
    # A plain `def` tool that returns an awaitable (it called an `async def`
    # without awaiting): FastMCP awaits it and answers with its result.
    await_results = False
    # Indentation of the JSON text made of a value that is not a str: mcp 1.10
    # to 2.3 indent by two, FastMCP and mcp 2.4 write it compact.
    json_indent = None

    def json(self, plain):
        return json_text(plain, self.json_indent)

    # -- tools/list -----------------------------------------------------------
    def describe(self, fn):
        from . import _doc
        return _doc(fn), {}

    def title(self, name, title, annotations):
        return title

    def output(self, annotation, structured_output=None):
        """(schema or None, 0 no structured content | 1 as returned | 2 under "result")."""
        if annotation is _MISSING or annotation is None or annotation is _NoneType or _is_any(annotation):
            return None, 0
        if _has(annotation, lambda t: t is bytes or _content_type(t)):
            return None, 0
        base = type_schema(annotation, "serialization")
        if base is None:
            return None, 0
        if is_object_schema(base):
            return tidy(base, self.inline_definitions, self.strip_titles), 1
        return tidy(wrap_schema(base), self.inline_definitions, self.strip_titles), 2

    # -- tools/call -----------------------------------------------------------
    def result(self, value, mode):
        whole = _whole_result(value)
        if whole is not None:
            return whole
        if value is None:
            return {"content": [], "structuredContent": {"result": None}} if mode == 2 else {"content": []}
        if isinstance(value, bytes):
            return {"content": [{"type": "text", "text": to_plain(value)}]}
        content = None
        if is_content(value):
            content = [block(value)]
        elif isinstance(value, (list, tuple)) and any(is_content(v) for v in value):
            content = [block(v) if is_content(v) else self._text_block(to_plain(v)) for v in value]
        if content is not None and mode == 0:
            return {"content": content}
        plain = to_plain(value)
        if content is None:
            # An empty list has no items to show, as None has no value.
            content = [] if plain is None or plain == [] and isinstance(value, (list, tuple)) \
                else [self._value_block(value, plain)]
        out = {"content": content}
        if mode == 2:
            out["structuredContent"] = {"result": plain}
        elif mode == 1 or (self.structured_dicts and type(plain) is dict):
            out["structuredContent"] = plain
        return out

    def _text_block(self, plain):
        return {"type": "text", "text": plain if type(plain) is str else self.json(plain)}

    def _value_block(self, value, plain):
        """The text block of a returned `value` whose JSON form is `plain`."""
        return self._text_block(plain)

    def invalid_arguments(self, name, exc):
        return str(exc)

    def tool_error(self, name, exc):
        return str(exc)

    # -- context ---------------------------------------------------------------
    def log_data(self, message, extra):
        return message

    # -- resources -------------------------------------------------------------
    def resource_text(self, value):
        """Text of a resource for a value that is neither str nor bytes."""
        return self.json(to_plain(value))

    def resource_error(self, uri, exc, template=False):
        return exc

    def prompt_error(self, name, exc):
        return exc


class FastMCPConventions(Conventions):
    """FastMCP (the `fastmcp` package), as observed with 4.2."""

    name = "fastmcp"
    auto_title = True
    resource_mime = "text/plain"
    # FastMCP advertises resources and prompts and lists them (empty) when the
    # server has none; attaching the dynamic registries does that here.
    # FastMCP writes `"isError": false` in every successful result, sends
    # `"data": ""` with the refusal of `arguments` that is no object, and words
    # the other refusals with Python's `repr` (measured with 4.2: an unknown
    # URI, an unknown prompt, a prompt called without a required argument,
    # whose names it prints as a set).
    engine = {"unknownToolResult": "Unknown tool: '{name}'", "registrationOrder": True,
              "invalidArgumentsError": "Invalid request parameters", "invalidArgumentsData": "",
              "explicitIsErrorFalse": True,
              "unknownResourceMessage": "Resource not found: {uri:repr}",
              "unknownPromptMessage": "Unknown prompt: {name:repr}",
              "missingPromptArgumentsMessage": "Missing required arguments: {{names:repr}}",
              "missingPromptArgumentsData": False,
              "dynamic": True}
    decode_uri_variables = True
    default_transport = "stdio"
    structured_dicts = True
    mask_errors = False
    await_results = True
    # 4.x leaves `"default": null` out of a parameter whose type rejects null
    # (`title: str = None`); 3.x writes it.
    drop_null_defaults = True

    def describe(self, fn):
        return parse_doc(fn)

    def title(self, name, title, annotations):
        if title:
            return title
        if annotations and annotations.get("title"):
            return annotations["title"]
        return name.replace("_", " ").replace("-", " ").title()

    def output(self, annotation, structured_output=None):
        bare = _strip_annotated(annotation)
        if bare in (list, tuple) or getattr(bare, "__name__", "") == "Sequence" and not getattr(bare, "__args__", None):
            return None, 0
        origin = getattr(bare, "__origin__", None)
        args = getattr(bare, "__args__", None) or ()
        if origin in (list, tuple) or getattr(origin, "__name__", "") == "Sequence":
            if origin is tuple:
                if len(args) == 2 and args[1] is Ellipsis and _is_any(args[0]):
                    return None, 0
            elif args and all(_is_any(a) for a in args):
                return None, 0
        return super().output(annotation)

    def invalid_arguments(self, name, exc, function=None):
        # FastMCP validates a call with pydantic's adapter for the function, which pydantic
        # names `call[<function>]` (and `@tool(name=...)` can make that differ from the tool).
        title = f"call[{function or name}]"
        return (type(exc) is Invalid and pydantic_wording(exc, title, self.hide_input_in_errors)) \
            or str(exc).replace(f" for call[{name}]\n", f" for {title}\n", 1)

    def tool_error(self, name, exc):
        if self.mask_errors:
            return f"Error calling tool {name!r}"
        return f"Error calling tool {name!r}: {exc}"

    def log_data(self, message, extra):
        return {"msg": message, "extra": extra}

    def resource_text(self, value):
        if value is None or isinstance(value, (dict, list, tuple, int, float, bool)):
            # `json.dumps(contents)` there: its default separators, ASCII only.
            return json_dumps_text(to_plain(value))
        raise TypeError(f"contents must be str, bytes, or list[ResourceContent], got {type(value).__name__}")

    def _own_error(self, exc):
        """FastMCP 4 passes the message of any of its own errors (`FastMCPError`,
        which there includes `ToolError`) through as it is, subclasses too."""
        if getattr(self, "major", None) == 3:
            return False
        return isinstance(exc, ToolError) or any(c.__name__ == "FastMCPError" for c in type(exc).__mro__)

    def resource_error(self, uri, exc, template=False):
        if isinstance(exc, McpError):
            return exc
        if type(exc).__name__ in ("ResourceError", "NotFoundError") or self._own_error(exc):
            return McpError(-32603, str(exc))
        if self.mask_errors:
            return McpError(-32603, f"Error reading resource {uri!r}")
        return McpError(-32603, f"Error reading resource {uri!r}: {exc}")

    def prompt_error(self, name, exc):
        if isinstance(exc, McpError):
            return exc
        if type(exc).__name__ == "PromptError" or self._own_error(exc):
            return McpError(-32603, str(exc))
        if self.mask_errors:
            return McpError(-32603, f"Error rendering prompt {name!r}")
        return McpError(-32603, f"Error rendering prompt {name!r}: {exc}")

    def json_argument_note(self, schema):
        """What the description of a prompt argument that is not a str says."""
        return f"Provide a value matching the following JSON schema: {schema}. Encode non-string values as JSON."


class FastMCP3Conventions(FastMCPConventions):
    """FastMCP 3.x where it differs from 4.x on the wire, as observed with 3.4.18."""

    major = 3
    auto_title = False
    drop_null_defaults = False
    # 3.x advertises `experimental`, answers every failed resources/read and
    # prompts/get with code 0, and a URI nothing serves with -32002.
    # The wording is that of 3.4.18: the unknown URI is reported twice over, and
    # a missing prompt argument as an error of rendering the prompt.
    engine = {**FastMCPConventions.engine, "experimentalCapabilities": {}, "readErrorCode": 0,
              "unknownResourceCode": -32002,
              "unknownResourceMessage": "Resource not found: Unknown resource: {uri:repr}",
              "missingPromptArgumentsMessage":
                  "Error rendering prompt {name:repr}: Missing required arguments: {{names:repr}}"}

    def title(self, name, title, annotations):
        # The title given, or the one in the annotations; none is made from the name.
        return title or (annotations.get("title") if annotations else None) or None

    def _value_block(self, value, plain):
        # Anything but a str is written as JSON, so a date is in quotes.
        return {"type": "text", "text": plain if isinstance(value, str) else self.json(plain)}

    def json_argument_note(self, schema):
        return f"Provide as a JSON string matching the following schema: {schema}"

    def template_mime(self, value, mime):
        """3.x gives what a template returns the MIME type of the value, not the
        template's: text/plain for a str, application/octet-stream for bytes,
        application/json for anything `json.dumps` writes. A list has to hold
        `ResourceContent` objects."""
        if isinstance(value, str):
            return "text/plain"
        if isinstance(value, (bytes, bytearray, memoryview)):
            return "application/octet-stream"
        if isinstance(value, list):
            for index, item in enumerate(value):
                if not hasattr(item, "_entry"):
                    raise TypeError(f"contents[{index}] must be ResourceContent, got {type(item).__name__}. "
                                    f"Use ResourceContent({item!r}) to wrap the value.")
            return mime
        if value is None or isinstance(value, (dict, tuple, int, float, bool)):
            return "application/json"
        return mime

    def variable_error(self, key, value, kind):
        """The error 3.x raises for a URI variable that does not convert: Python's own."""
        try:
            {"int": int, "float": float}.get(kind, str)(value)
        except ValueError as e:
            return e
        return ValueError(f"Invalid boolean value for {key}: {value!r}" if kind == "bool"
                          else f"Invalid {kind} value for {key}: {value!r}")


class SDKConventions(Conventions):
    """The official Python SDK's `MCPServer` (mcp 2.x)."""

    name = "mcp"
    forbid_extra_arguments = False
    parse_json_strings = True
    inline_definitions = False
    strip_titles = False
    hide_input_in_errors = True
    unannotated_schema = {"type": "string"}
    string_metadata_is_description = False
    empty_description = ""
    resource_mime = "text/plain"
    # mcp 2.x advertises resources and prompts and lists them (empty) when the
    # server has none; attaching the dynamic registries does that here.
    # The SDK writes `"isError": false` in every successful result, sends
    # `"data": ""` with the refusal of `arguments` that is no object, and has
    # its own words for an unknown URI, an unknown prompt and a prompt called
    # without a required argument (the names printed as a Python set). The
    # same texts were measured with 1.6, 1.x, 2.1, 2.2, 2.3 and 2.x.
    engine = {"unknownToolResult": "Unknown tool: {name}", "registrationOrder": True,
              "invalidArgumentsError": "Invalid request parameters", "invalidArgumentsData": "",
              "explicitIsErrorFalse": True,
              "unknownResourceMessage": "Unknown resource: {uri}",
              "unknownPromptMessage": "Unknown prompt: {name}",
              "missingPromptArgumentsMessage": "Missing required arguments: {{names:repr}}",
              "missingPromptArgumentsData": False,
              "dynamic": True}
    decode_uri_variables = True
    validate_with_pydantic = True
    default_transport = "stdio"
    mask_errors = True
    # What `resources/read` returns carries the `_meta` of the resource (mcp 2.x).
    contents_meta = True
    error_code = None

    def describe(self, fn):
        doc = getattr(fn, "__doc__", None)
        if not isinstance(doc, str):
            return "", {}
        if sys.version_info < (3, 13):
            # 3.13 dedents docstrings when it compiles them; do the same.
            lines = doc.split("\n")
            indent = min((len(l) - len(l.lstrip()) for l in lines[1:] if l.strip()), default=0)
            doc = "\n".join([lines[0]] + [l[indent:] if l.strip() else "" for l in lines[1:]])
        return doc, {}

    def output(self, annotation, structured_output=None):
        if structured_output is False or annotation is _MISSING:
            return None, 0
        bare = _strip_annotated(annotation)
        if bare in (dict, list, tuple, set, frozenset) or _is_any(bare):
            return None, 0
        if _has(bare, _content_type):
            return None, 0
        wrap = True
        origin = getattr(bare, "__origin__", None)
        if bare is None or bare is _NoneType:
            pass
        elif origin is dict:
            args = getattr(bare, "__args__", ())
            wrap = not (len(args) == 2 and args[0] is str)
        elif origin is None and isinstance(bare, type):
            if hasattr(bare, "model_json_schema") or hasattr(bare, "__required_keys__"):
                wrap = False
            elif bare in (str, int, float, bool, bytes):
                pass
            elif _schema._hints(bare):
                wrap = False
            else:
                return None, 0
        base = type_schema(annotation, "serialization" if not wrap else "validation")
        if base is None:
            return None, 0
        if not wrap:
            return tidy(base, self.inline_definitions, self.strip_titles), 1
        return tidy(wrap_schema(base), self.inline_definitions, self.strip_titles), 2

    def result(self, value, mode):
        whole = _whole_result(value)
        if whole is not None:
            return whole
        content = []
        self._content(value, content)
        if mode == 0:
            return {"content": content}
        if not content and isinstance(value, (list, tuple)):
            content.append({"type": "text", "text": "[]"})
        plain = to_plain(value)
        return {"content": content, "structuredContent": {"result": plain} if mode == 2 else plain}

    def _content(self, value, out):
        if value is None:
            return
        if is_content(value):
            out.append(block(value))
        elif isinstance(value, (list, tuple)):
            for item in value:
                self._content(item, out)
        elif isinstance(value, str):
            out.append({"type": "text", "text": value})
        else:
            out.append({"type": "text", "text": self.json(to_plain(value))})

    def invalid_arguments(self, name, exc, function=None):
        # The SDK validates with a model named after the function (which
        # `@tool(name=...)` can make differ from the tool's name).
        text = type(exc) is Invalid and pydantic_wording(
            exc, f"{function or name}Arguments", self.hide_input_in_errors, ("Field required", "missing"))
        if not text:
            text = str(exc).replace(f" for call[{name}]\n", f" for {function or name}Arguments\n", 1)
        return f"Error executing tool {name}: {text}"

    def tool_error(self, name, exc):
        if self.mask_errors and not isinstance(exc, ToolError):
            return f"Error executing tool {name}"
        return f"Error executing tool {name}: {exc}"

    def resource_text(self, value):
        return self.json(to_plain(value))

    def resource_error(self, uri, exc, template=False):
        if isinstance(exc, McpError):
            return exc
        data = {"uri": uri}
        if type(exc).__name__ == "ResourceError":
            return McpError(-32603, str(exc), data)
        if template:
            return McpError(-32603, f"Error creating resource from template {uri}", data)
        return McpError(-32603, f"Error reading resource {uri}", data)

    def prompt_error(self, name, exc):
        if isinstance(exc, McpError):
            return exc
        return McpError(-32603, "Internal server error")


class SDK22Conventions(SDKConventions):
    """mcp 2.0 to 2.3 (observed with 2.1.1, 2.2.0 and 2.3.0): a failed
    `prompts/get` is answered with code 0 and the exception's text, validation
    errors show the rejected input, and JSON text is indented by two.
    `capabilities.experimental` is advertised up to 2.2 (`SDK23Conventions`
    is 2.3, which no longer does)."""

    hide_input_in_errors = False
    json_indent = 2
    engine = {**SDKConventions.engine, "experimentalCapabilities": {}, "unknownPromptCode": 0,
              "missingPromptArgumentsCode": 0}

    def prompt_error(self, name, exc, rendering=True):
        if isinstance(exc, McpError):
            return exc
        # What the prompt function raises is reported without its text; an error of the
        # server's own `get_prompt` (an override) with it.
        return McpError(0, f"Error rendering prompt {name}" if rendering else str(exc))


class SDK23Conventions(SDK22Conventions):
    engine = {**SDKConventions.engine, "unknownPromptCode": 0, "missingPromptArgumentsCode": 0}


class SDK1Conventions(SDKConventions):
    """`mcp.server.fastmcp.FastMCP` of the official SDK's 1.x line."""

    name = "mcp1"
    json_indent = 2
    mask_errors = False
    contents_meta = False
    error_code = 0
    # 1.x answers every failed resources/read and prompts/get with code 0.
    # It also advertises resources and prompts and lists them (empty) when the
    # server has none; attaching the dynamic registries does that here.
    engine = {**SDKConventions.engine, "readErrorCode": 0, "experimentalCapabilities": {}, "dynamic": True}
    decode_uri_variables = False
    hide_input_in_errors = False

    def output(self, annotation, structured_output=None):
        # 1.x treats the `mcp.types` content models as any other pydantic model.
        if structured_output is not False and annotation is not _MISSING:
            bare = _strip_annotated(annotation)
            if _has(bare, _content_type):
                return _content_models_output(bare)
        schema, mode = SDKConventions.output(self, annotation, structured_output)
        bare = _strip_annotated(annotation)
        if mode == 1 and hasattr(bare, "__dataclass_fields__") and isinstance(schema.get("properties"), dict):
            # 1.x builds its model from the class's annotations: a field is optional only when
            # the class itself holds a value for it, so one with a default_factory is required.
            required = [name for name in schema["properties"] if not hasattr(bare, name)]
            schema = {k: v for k, v in schema.items() if k != "required"}
            if required:
                schema["required"] = required
        return schema, mode

    def result(self, value, mode):
        out = SDKConventions.result(self, value, mode)
        if mode and "structuredContent" in out and _whole_result(value) is None and (
                is_content(value) or isinstance(value, (list, tuple)) and any(is_content(v) for v in value)):
            dumped = _content_models_dump(value)
            out["structuredContent"] = {"result": dumped} if mode == 2 else dumped
        return out

    def resource_error(self, uri, exc, template=False):
        if isinstance(exc, McpError):
            return exc
        if template:
            return McpError(0, "Error creating resource from template: "
                               f"Error creating resource from template: {exc}")
        return McpError(0, f"Error reading resource {uri}: {exc}")

    def prompt_error(self, name, exc):
        if isinstance(exc, McpError):
            return exc
        return McpError(0, f"Error rendering prompt {name}: {exc}")


def _content_models_output(tp):
    """(outputSchema, mode) for an annotation made of `mcp.types` content
    models, lists of them and unions of them; (None, 0) for any other shape."""
    from . import _mcp_schema
    names = []

    def schema(tp):
        # On Python 3.10 `list[X]` is itself an instance of `type`.
        if isinstance(tp, type) and getattr(tp, "__origin__", None) is None:
            if tp is _NoneType:
                return {"type": "null"}
            if tp.__name__ in _mcp_schema.DEFS and (hasattr(tp, "_content") or hasattr(tp, "model_dump")):
                names.append(tp.__name__)
                return {"$ref": "#/$defs/" + tp.__name__}
            return None
        origin, args = getattr(tp, "__origin__", None), getattr(tp, "__args__", None) or ()
        if origin is list or getattr(origin, "__name__", "") == "Sequence":
            items = schema(args[0]) if len(args) == 1 else None
            return None if items is None else {"items": items, "type": "array"}
        if type(tp).__name__ in ("UnionType", "_UnionGenericAlias"):
            branches = [schema(arg) for arg in args]
            return None if None in branches else {"anyOf": branches}
        return None

    body = schema(tp)
    if body is None:
        return None, 0
    if "$ref" in body:
        name = names[0]
        defs = _mcp_schema.closure(names)
        defs.pop(name)
        return ({"$defs": defs, **_mcp_schema.DEFS[name]} if defs else dict(_mcp_schema.DEFS[name])), 1
    return {"$defs": _mcp_schema.closure(names), "properties": {"result": {**body, "title": "Result"}},
            "required": ["result"], "type": "object"}, 2


def _content_models_dump(value):
    if isinstance(value, (list, tuple)):
        return [_content_models_dump(v) for v in value]
    if is_content(value):
        from . import _mcp_schema
        name = type(value).__name__
        if name in _mcp_schema.DEFS:
            return _mcp_schema.dump(name, block(value))
    return to_plain(value)


class SDK1LegacyConventions(SDK1Conventions):
    """mcp 1.x before 1.10 (observed with 1.6.0): no output schemas, no
    structured content, and results written with `json.dumps`."""

    name = "mcp1-legacy"
    # What `prompts/get` answers has no description before 1.10.
    prompt_result_description = False

    def json(self, plain):
        return json_dumps_text(plain)

    def output(self, annotation, structured_output=None):
        return None, 0

    def _content(self, value, out):
        if value is None or isinstance(value, (str, list, tuple)) or is_content(value):
            return SDK1Conventions._content(self, value, out)
        try:
            import json
            core = sys.modules.get("pydantic_core")
            text = json.dumps(core.to_jsonable_python(value) if core is not None else to_plain(value))
        except Exception:
            text = str(value)
        out.append({"type": "text", "text": text})


# ---------------------------------------------------------------------------
# Registration
# ---------------------------------------------------------------------------

def context_parameter(fn):
    names, _, hints = _signature(fn)
    for name in names:
        hint = hints.get(name)
        args = getattr(hint, "__args__", None)
        if args and len(args) == 2 and _NoneType in args and not isinstance(hint, type):
            # `Context | None = None`: the context all the same.
            hint = args[0] if args[1] is _NoneType else args[1]
        if isinstance(hint, type) and issubclass(hint, Context):
            return name
        if isinstance(hint, str) and hint.split(".")[-1] == "Context":
            return name
    return None


def register_tool(server, fn, *, name=None, title=None, description=None, input_schema=None,
                  output_schema=_MISSING, annotations=None, meta=None, structured_output=None,
                  inline=None, **spec_options):
    """Build the spec and the handler of one tool under the server's conventions."""
    conv = server._conv
    name = name or getattr(fn, "__name__", None) or type(fn).__name__
    target = fn if hasattr(fn, "__code__") else fn.__call__
    ctx_name = context_parameter(target)
    doc, param_docs = conv.describe(target)
    if description is None:
        description = doc if doc else conv.empty_description
    if annotations is not None and not isinstance(annotations, dict):
        annotations = to_plain(annotations)
        annotations = {k: v for k, v in annotations.items() if v is not None}
    arguments = Arguments(target, (ctx_name,), conv, param_docs, name)
    if conv.coerce_arguments:
        schema, validate = input_schema or arguments.schema, arguments.validate
    else:
        from . import _input_schema
        schema, validate = input_schema or _input_schema(target, skip=(ctx_name,)), None

    mode = 0
    if output_schema is _MISSING or output_schema is Ellipsis:
        output_schema = None
        if conv.output_schemas:
            output_schema, mode = conv.output(arguments.hints.get("return", _MISSING), structured_output)
    elif output_schema is not None:
        mode = 2 if output_schema.get("x-fastmcp-wrap-result") else 1
    convert = conv.result
    is_async = _is_async(target)
    wrap_text = mode == 2
    text_ok = mode != 1

    def finish(value):
        # A str goes back as it is: the engine makes the text block (and the
        # structured copy, when the tool's flags say so).
        if type(value) is str and text_ok:
            return value
        return _Raw(convert(value, mode))

    invalid, failed = conv.invalid_arguments, conv.tool_error
    function_name = getattr(target, "__name__", name)
    if function_name != name and isinstance(conv, (SDKConventions, FastMCPConventions)):
        def invalid(name, exc, shown=invalid):
            return shown(name, exc, function_name)
    settle = conv.await_results
    if validate is None:
        validate = _as_given
    if is_async:
        async def run(kwargs):
            try:
                return finish(await fn(**kwargs))
            except (ToolError, McpError) as e:
                raise _tool_failure(conv, name, e) from None
            except Exception as e:
                raise ToolError(failed(name, e)) from e

        def call(args, ctx=None):
            try:
                kwargs = validate(args if args is not None else {})
            except Exception as e:
                raise ToolError(invalid(name, e)) from None
            if ctx_name is not None:
                kwargs[ctx_name] = ctx
            return run(kwargs)
    else:
        def call(args, ctx=None):
            try:
                kwargs = validate(args if args is not None else {})
            except Exception as e:
                raise ToolError(invalid(name, e)) from None
            if ctx_name is not None:
                kwargs[ctx_name] = ctx
            try:
                value = fn(**kwargs)
                if settle and hasattr(value, "__await__"):
                    value = _settle(server, value)
                return finish(value)
            except (ToolError, McpError) as e:
                raise _tool_failure(conv, name, e) from None
            except Exception as e:
                raise ToolError(failed(name, e)) from e

    def revalidate(new):
        # `server._tool_manager.get_tool(name).fn_metadata.arg_model = Model` (mcp 2.x).
        nonlocal validate
        validate = new
    call.revalidate, call.arguments, call.function_name = revalidate, arguments, function_name
    call.wraps_result = mode == 2

    flags = (FLAG_WRAP_TEXT if wrap_text else 0) | (FLAG_NO_CTX if ctx_name is None else 0)
    spec = {
        "name": name,
        "title": conv.title(name, title, annotations),
        "description": description,
        "inputSchema": schema,
        "outputSchema": output_schema,
        "annotations": annotations,
        "meta": meta,
        # Arguments are validated above, where they are also converted; the
        # result is built from the declared type.
        # An McpError raised by the handler is the JSON-RPC error, as in the frameworks.
        "rpcErrors": True if conv.engine else None,
        "skipInputValidation": True if conv.coerce_arguments else None,
        "skipOutputValidation": True if output_schema is not None else None,
    }
    spec.update(spec_options)
    return spec, (call, is_async, True, None, bool(inline), flags)


def _as_given(args):
    return args


def argument_model(arguments, name, hide_input=True):
    """The pydantic model the SDK keeps as `Tool.fn_metadata.arg_model`: one
    field per parameter, `model_dump_one_level()` for the call's keywords."""
    import typing
    pyd = _pydantic()

    class ArgModelBase(pyd.BaseModel):
        model_config = pyd.ConfigDict(arbitrary_types_allowed=True, hide_input_in_errors=hide_input)

        def model_dump_one_level(self):
            return {info.alias or field: getattr(self, field) for field, info in type(self).model_fields.items()}

    fields = {}
    for n in arguments.names:
        field = n
        if callable(getattr(pyd.BaseModel, n, None)):
            # A parameter named like a method of BaseModel (`copy`, `json`): the SDK
            # keeps it as an alias of `field_<name>`.
            field, info = f"field_{n}", pyd.Field(alias=n)
        else:
            info = pyd.Field()
        tp = typing.Annotated[arguments.hints.get(n, typing.Any), info]
        fields[field] = (tp, arguments.defaults[n]) if n in arguments.defaults else tp
    return pyd.create_model(f"{name}Arguments", __base__=ArgModelBase, **fields)


def model_validator(model, arguments):
    """Validate a call with `model` the way the SDK does: JSON in a string is
    decoded for parameters that are not text, then `model_validate`."""
    # The SDK's own rule (`field_info.annotation is not str`): only a parameter
    # declared exactly `str` keeps a string that holds a JSON list, object,
    # true, false or null; `str | None` does not.
    targets = frozenset(n for n in arguments.names
                        if _strip_annotated(arguments.hints.get(n, object)) is not str)

    def validate(args):
        for n in targets:
            v = args.get(n)
            if type(v) is str:
                import json
                try:
                    parsed = json.loads(v)
                except (ValueError, RecursionError):
                    continue
                if not isinstance(parsed, (str, int, float)):
                    args[n] = parsed
        return model.model_validate(args).model_dump_one_level()
    return validate


def _settle(server, value):
    """The result of an awaitable that a plain `def` tool returned (FastMCP
    awaits it). Runs on the server's event loop when it has one."""
    import asyncio

    async def wait():
        return await value
    loop = getattr(server, "_loop", None)
    if loop is not None and loop.is_running():
        return asyncio.run_coroutine_threadsafe(wait(), loop).result()
    return asyncio.run(wait())


def _tool_failure(conv, name, exc):
    if isinstance(exc, McpError):
        return exc
    if isinstance(conv, SDKConventions):
        return ToolError(conv.tool_error(name, exc))
    return exc


def _template_arguments(fn, uri, ctx_name, conv):
    """Converters for the URI variables of a template, by parameter annotation."""
    names, _, hints = _signature(fn)
    plan = {}
    for n in names:
        if n == ctx_name or n not in hints:
            continue
        convert = coercer(hints[n])
        if convert is not None and hints[n] is not str:
            plan[n] = (convert, getattr(_strip_annotated(hints[n]), "__name__", "value"))
    return plan


def register_resource(server, uri, fn, *, name=None, title=None, description=None, mime_type=None,
                      meta=None, annotations=None):
    conv = server._conv
    ctx_name = context_parameter(fn)
    doc, _ = conv.describe(fn)
    if description is None:
        description = doc if doc else conv.empty_description
    mime = mime_type or conv.resource_mime
    common = {"name": name or fn.__name__, "title": title, "description": description,
              "mimeType": mime, "meta": meta}
    is_async = _is_async(fn)
    template = "{" in uri
    plan = _template_arguments(fn, uri, ctx_name, conv) if template else {}
    whole = None
    if template and getattr(conv, "validate_with_pydantic", False) and _pydantic() is not None:
        # The SDK validates the variables against the function as a whole.
        whole, plan = _whole_validator(fn, ctx_name, conv), {}
    error = conv.resource_error
    names = _signature(fn)[0]
    decode = conv.decode_uri_variables

    def kwargs_for(args, ctx):
        kwargs = {}
        if template:
            for key, value in args["params"].items():
                key = key.rstrip("*")
                if key not in names:
                    continue
                if decode and "%" in value:
                    value = _unquote(value)
                if key in plan:
                    convert, kind = plan[key]
                    try:
                        value = convert(value)
                    except Invalid:
                        if getattr(conv, "major", None) == 3:
                            raise error(args.get("uri") or uri, conv.variable_error(key, value, kind),
                                        True) from None
                        if conv.name != "fastmcp":
                            raise error(args.get("uri") or uri, ValueError(
                                f"Invalid {kind} value for {key}: {value!r}"), True) from None
                        raise McpError(-32602, f"Invalid {kind} value for {key}: {value!r}") from None
                kwargs[key] = value
            if whole is not None:
                kwargs = whole(kwargs)
        if ctx_name:
            kwargs[ctx_name] = ctx
        return kwargs

    stamp = meta if getattr(conv, "contents_meta", False) else None

    template_mime = getattr(conv, "template_mime", None) if template else None

    def finish(value, args):
        result = resource_result(conv, value, args.get("uri") or uri,
                                 template_mime(value, mime) if template_mime else mime)
        if stamp:
            # mcp 2.x: what is read carries the `_meta` of the resource it came from.
            for entry in result.value["contents"]:
                entry.setdefault("_meta", stamp)
        return result

    if is_async:
        async def run(args, kwargs):
            try:
                return finish(await fn(**kwargs), args)
            except Exception as e:
                raise error(args.get("uri") or uri, e, template) from None

        def call(args, ctx):
            return run(args, kwargs_for(args, ctx))
    else:
        def call(args, ctx):
            try:
                return finish(fn(**kwargs_for(args, ctx)), args)
            except Exception as e:
                raise error(args.get("uri") or uri, e, template) from None

    spec = {"uriTemplate" if template else "uri": uri, "annotations": annotations, **common}
    return template, spec, (call, is_async, True, None, False)


def _whole_validator(fn, ctx_name, conv):
    shape = Arguments(fn, (ctx_name,), _PromptShape(conv), None, fn.__name__)
    marker, plain = f" for call[{fn.__name__}]\n", f" for {fn.__name__}\n"

    def validate(kwargs):
        try:
            return shape.validate(kwargs)
        except Exception as e:
            raise ValueError(str(e).replace(marker, plain, 1)) from None
    return validate


def _unquote(text):
    from urllib.parse import unquote
    return unquote(text)


def resource_result(conv, value, uri, mime):
    contents = getattr(value, "_resource_contents", None)
    if contents is not None:
        return _Raw({"contents": contents(uri, mime)})
    if isinstance(value, dict) and "contents" in value and isinstance(value["contents"], list) \
            and conv.name == "tower-mcp":
        return _Raw(value)
    entry = {"uri": uri}
    if mime:
        entry["mimeType"] = mime
    if isinstance(value, str):
        entry["text"] = value
    elif isinstance(value, (bytes, bytearray, memoryview)):
        entry["blob"] = _b64(bytes(value))
        entry.setdefault("mimeType", "application/octet-stream")
    else:
        entry["text"] = conv.resource_text(value)
        entry.setdefault("mimeType", "application/json")
    return _Raw({"contents": [entry]})


def register_prompt(server, fn, *, name=None, title=None, description=None, arguments=None, meta=None):
    conv = server._conv
    name = name or fn.__name__
    ctx_name = context_parameter(fn)
    doc, param_docs = conv.describe(fn)
    if description is None:
        description = doc if doc else conv.empty_description
    names, defaults, hints = _signature(fn)
    names = [n for n in names if n != ctx_name]
    shape = Arguments(fn, (ctx_name,), _PromptShape(conv), param_docs, name)
    props = shape.schema.get("properties", {})
    converters, listed = {}, []
    pyd = _pydantic()
    for n in names:
        entry = {"name": n}
        text = props.get(n, {}).get("description")
        tp = hints.get(n, _MISSING)
        # FastMCP 4 tests the annotation as written: `Annotated[str, Field(...)]` is not `str`.
        bare = tp if conv.name == "fastmcp" and getattr(conv, "major", None) != 3 else _strip_annotated(tp)
        if tp is not _MISSING and bare is not str:
            if conv.name == "fastmcp":
                schema = type_schema(tp)
                if schema is not None:
                    import json
                    note = conv.json_argument_note(json.dumps(schema, separators=(",", ":")))
                    text = f"{text}\n\n{note}" if text else note
                converters[n] = _json_argument(n, tp, pyd, getattr(fn, "__annotations__", {}).get(n, tp),
                                               getattr(conv, "major", None) == 3)
            elif pyd is None:
                convert = coercer(tp)
                if convert is not None:
                    converters[n] = convert
        if text:
            entry["description"] = text
        entry["required"] = n not in defaults or _is_required_field(defaults[n])
        listed.append(entry)
    field_defaults = {n: _field_default(d) for n, d in defaults.items() if _is_field(d)}
    whole = None
    if conv.name != "fastmcp" and pyd is not None and names:
        whole = _whole_validator(fn, ctx_name, conv)
    is_async = _is_async(fn)
    error = conv.prompt_error
    required = [e["name"] for e in listed if e["required"]]

    def kwargs_for(args, ctx):
        kwargs = {}
        missing = [n for n in required if n not in args]
        if missing:
            raise McpError(conv.error_code if getattr(conv, "error_code", None) is not None else -32602,
                           "Missing required arguments: " + repr(set(missing)))
        for key in names:  # in declaration order: the first bad argument is the one reported
            if key in args:
                convert = converters.get(key)
                kwargs[key] = args[key] if convert is None else convert(args[key])
        if whole is not None:
            kwargs = whole(kwargs)
        for key, value in field_defaults.items():
            kwargs.setdefault(key, value)
        if ctx_name:
            kwargs[ctx_name] = ctx
        return kwargs

    def finish(value):
        return _Raw(prompt_result(conv, value, description))

    if is_async:
        async def run(kwargs):
            try:
                return finish(await fn(**kwargs))
            except Exception as e:
                raise error(name, e) from None

        def call(args, ctx):
            try:
                kwargs = kwargs_for(args, ctx)
            except McpError:
                raise
            except Exception as e:
                raise error(name, e) from None
            return run(kwargs)
    else:
        def call(args, ctx):
            try:
                return finish(fn(**kwargs_for(args, ctx)))
            except McpError:
                raise
            except Exception as e:
                raise error(name, e) from None

    spec = {"name": name, "title": title, "description": description,
            "arguments": arguments if arguments is not None else listed, "meta": meta}
    return spec, (call, is_async, True, None, False)


class _PromptShape:
    """Conventions for reading a prompt's parameters: only descriptions matter."""

    def __init__(self, conv):
        self.string_metadata_is_description = conv.string_metadata_is_description
        self.unannotated_schema = None
        self.parse_json_strings = False
        self.forbid_extra_arguments = False
        self.inline_definitions = True
        self.strip_titles = True
        self.hide_input_in_errors = False


def _is_field(default):
    return type(default).__name__ == "FieldInfo" and hasattr(default, "is_required")


def _is_required_field(default):
    return _is_field(default) and default.is_required()


def _field_default(field):
    return field.get_default(call_default_factory=True)


def _json_argument(name, tp, pyd, written=None, report_last=False):
    """FastMCP: a prompt argument that is not a str arrives as JSON text.
    `written` is the annotation as the source has it (a str under
    `from __future__ import annotations`), which is what the error names."""
    shown = written if isinstance(written, str) else _type_name(tp)
    def convert(value):
        if not isinstance(value, str):
            return value
        if pyd is not None:
            adapter = pyd.TypeAdapter(tp)
            try:
                return adapter.validate_json(value)
            except Exception as first:
                try:
                    return adapter.validate_python(value)
                except Exception as last:
                    # 4.x reports why the value is not JSON; 3.x why it is not the type.
                    raise McpError(-32602, f"Could not convert argument {name!r} with value {value!r} "
                                           f"to expected type {shown}. Error: {last if report_last else first}"
                                   ) from None
        import json
        convert_ = coercer(tp)
        try:
            parsed = json.loads(value)
        except ValueError:
            parsed = value
        try:
            return parsed if convert_ is None else convert_(parsed)
        except Invalid as e:
            raise McpError(-32602, f"Could not convert argument {name!r} with value {value!r} "
                                   f"to expected type {shown}. Error: {e}") from None
    return convert


def _type_name(tp):
    return repr(tp)


def _message(conv, item):
    made = getattr(item, "_message", None)
    if made is not None:
        return made()
    if isinstance(item, str):
        return {"role": "user", "content": {"type": "text", "text": item}}
    if hasattr(item, "role") and hasattr(item, "content") and hasattr(item, "model_dump"):
        return item.model_dump(mode="json", by_alias=True, exclude_none=True)
    if conv.name != "fastmcp":
        if isinstance(item, dict) and "role" in item:
            content = item.get("content")
            if isinstance(content, str):
                content = {"type": "text", "text": content}
            elif is_content(content):
                content = block(content)
            return {"role": item["role"], "content": content}
        if isinstance(item, dict):
            # The SDK validates a dict as a message; one without a role is not one.
            raise ValueError(f"Could not convert prompt result to message: {item}")
        return {"role": "user", "content": {"type": "text", "text": conv.json(to_plain(item))}}
    return None


def prompt_result(conv, value, description):
    whole = getattr(value, "_prompt_result", None)
    if whole is not None:
        out = whole()
        if "description" not in out and description:
            out["description"] = description
        return out
    if conv.name == "fastmcp":
        if isinstance(value, str):
            items = [value]
        elif isinstance(value, (list, tuple)):
            items = value
        else:
            raise TypeError("Prompt must return str, list[Message], or PromptResult, "
                            f"got {type(value).__name__}")
        messages = []
        for index, item in enumerate(items):
            message = _message(conv, item)
            if message is None:
                raise TypeError(f"messages[{index}] must be Message or str, got {type(item).__name__}. "
                                f"Use Message({item!r}) to wrap the value.")
            messages.append(message)
    else:
        items = value if isinstance(value, (list, tuple)) else [value]
        messages = [_message(conv, item) for item in items]
    out = {"messages": messages}
    if getattr(conv, "prompt_result_description", True) and description is not None and (
            description or conv.empty_description is not None):
        out["description"] = description
    return out
