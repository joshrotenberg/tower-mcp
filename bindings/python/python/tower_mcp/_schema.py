"""JSON Schema from Python type hints, without importing pydantic or typing.

Covers what tool signatures use in practice: str, int, float, bool, None,
list/tuple/set/dict (bare or parameterised), Optional and unions, Literal,
Enum, Annotated, dataclasses, TypedDict, and pydantic models when the user's
own code already imported pydantic.
"""

import sys

_PRIMITIVES = {str: "string", int: "integer", float: "number", bool: "boolean", bytes: "string"}
_NoneType = type(None)


def _origin(tp):
    return getattr(tp, "__origin__", None)


def _is_union(tp):
    name = type(tp).__name__
    return name in ("UnionType", "_UnionGenericAlias") or getattr(_origin(tp), "_name", None) == "Union" or name == "Union"


def schema_for(tp, defs=None):
    """The schema for one annotation."""
    if defs is None:
        defs = {}
    if tp is None or tp is _NoneType:
        return {"type": "null"}
    if tp in _PRIMITIVES:
        return {"type": _PRIMITIVES[tp]}
    if isinstance(tp, str) or tp is object or getattr(tp, "_name", None) == "Any":
        return {}
    origin = _origin(tp)
    args = getattr(tp, "__args__", ())
    if hasattr(tp, "__metadata__"):  # Annotated[T, ...]
        out = schema_for(args[0] if args else origin, defs)
        for meta in tp.__metadata__:
            if isinstance(meta, str):
                out = {**out, "description": meta}
            else:
                desc = getattr(meta, "description", None)
                if isinstance(desc, str):
                    out = {**out, "description": desc}
                for attr, key in (("ge", "minimum"), ("le", "maximum"), ("gt", "exclusiveMinimum"),
                                  ("lt", "exclusiveMaximum"), ("min_length", "minLength"),
                                  ("max_length", "maxLength"), ("pattern", "pattern")):
                    val = getattr(meta, attr, None)
                    if val is not None and not callable(val):
                        out = {**out, key: val}
        return out
    if _is_union(tp):
        options = [schema_for(a, defs) for a in args if a is not _NoneType]
        if len(args) != len(options):
            options.append({"type": "null"})
        return options[0] if len(options) == 1 else {"anyOf": options}
    if getattr(origin, "_name", None) == "Literal" or type(tp).__name__ == "_LiteralGenericAlias":
        values = list(args)
        kinds = {_PRIMITIVES.get(type(v)) for v in values}
        out = {"enum": values}
        if len(kinds) == 1 and None not in kinds:
            out["type"] = kinds.pop()
        return out
    base = origin or tp
    if base in (list, set, frozenset) or getattr(base, "__name__", "") in ("Sequence", "Iterable", "Collection", "MutableSequence", "AbstractSet"):
        out = {"type": "array"}
        if args:
            out["items"] = schema_for(args[0], defs)
        if base in (set, frozenset):
            out["uniqueItems"] = True
        return out
    if base is tuple:
        if not args:
            return {"type": "array"}
        if len(args) == 2 and args[1] is Ellipsis:
            return {"type": "array", "items": schema_for(args[0], defs)}
        return {"type": "array", "prefixItems": [schema_for(a, defs) for a in args],
                "minItems": len(args), "maxItems": len(args)}
    if base is dict or getattr(base, "__name__", "") in ("Mapping", "MutableMapping"):
        out = {"type": "object"}
        if len(args) == 2 and args[1] is not object:
            extra = schema_for(args[1], defs)
            if extra:
                out["additionalProperties"] = extra
        return out
    if isinstance(tp, type):
        enum = sys.modules.get("enum")
        if enum is not None and issubclass(tp, enum.Enum):
            values = [m.value for m in tp]
            kinds = {_PRIMITIVES.get(type(v)) for v in values}
            out = {"enum": values}
            if len(kinds) == 1 and None not in kinds:
                out["type"] = kinds.pop()
            return out
        if hasattr(tp, "model_json_schema"):  # pydantic v2 model
            out = dict(tp.model_json_schema())
            defs.update(out.pop("$defs", {}))
            return out
        fields = getattr(tp, "__dataclass_fields__", None)
        if fields is not None:
            import dataclasses
            hints = _hints(tp)
            props, required = {}, []
            for name, field in fields.items():
                props[name] = schema_for(hints.get(name, field.type), defs)
                if field.default is dataclasses.MISSING and field.default_factory is dataclasses.MISSING:
                    required.append(name)
            out = {"type": "object", "properties": props}
            if required:
                out["required"] = required
            return out
        if hasattr(tp, "__required_keys__"):  # TypedDict
            hints = _hints(tp)
            out = {"type": "object", "properties": {k: schema_for(v, defs) for k, v in hints.items()}}
            if tp.__required_keys__:
                out["required"] = sorted(tp.__required_keys__)
            return out
        name = tp.__name__
        if name in ("datetime", "date", "time"):
            return {"type": "string", "format": "date-time" if name == "datetime" else name}
        if name in ("Path", "PurePath", "PosixPath", "UUID", "Decimal"):
            return {"type": "string"}
    return {}


def _hints(obj):
    """Annotations with string annotations resolved, importing typing only if needed."""
    raw = getattr(obj, "__annotations__", None) or {}
    if not any(isinstance(v, str) for v in raw.values()):
        return raw
    import typing
    try:
        return typing.get_type_hints(obj, include_extras=True)
    except Exception:
        return raw


def signature(fn):
    """(parameter names, {name: default}, hints) of a plain function, without `inspect`."""
    code = fn.__code__
    count = code.co_argcount + code.co_kwonlyargcount
    names = list(code.co_varnames[:count])
    if names and names[0] in ("self", "cls") and hasattr(fn, "__self__"):
        names = names[1:]
    defaults = {}
    positional = code.co_varnames[:code.co_argcount]
    for name, value in zip(reversed(positional), reversed(fn.__defaults__ or ())):
        defaults[name] = value
    defaults.update(fn.__kwdefaults__ or {})
    return names, defaults, _hints(fn)


def input_schema(fn, skip=()):
    """The `inputSchema` for a function's parameters."""
    names, defaults, hints = signature(fn)
    defs, props, required = {}, {}, []
    for name in names:
        if name in skip:
            continue
        prop = schema_for(hints[name], defs) if name in hints else {}
        if name in defaults:
            default = defaults[name]
            if default is None or isinstance(default, (str, int, float, bool, list, dict)):
                prop = {**prop, "default": default}
        else:
            required.append(name)
        props[name] = prop
    out = {"type": "object", "properties": props}
    if required:
        out["required"] = required
    if defs:
        out["$defs"] = defs
    return out
