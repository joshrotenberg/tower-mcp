"""JSON Schema from Python type hints, without importing pydantic or typing.

Covers what tool signatures use in practice: str, int, float, bool, None,
list/tuple/set/dict (bare or parameterised), Optional and unions, Literal,
Enum, Annotated, dataclasses, TypedDict, and pydantic models when the user's
own code already imported pydantic.
"""

import sys

_PRIMITIVES = {str: "string", int: "integer", float: "number", bool: "boolean"}
_NoneType = type(None)
NO_DEFAULT = object()
_FORMATS = {"datetime": "date-time", "date": "date", "time": "time", "timedelta": "duration",
            "Path": "path", "PurePath": "path", "PosixPath": "path", "WindowsPath": "path", "UUID": "uuid"}


def default_value(value):
    """A parameter default as it appears in a schema, or NO_DEFAULT if it has no JSON form."""
    enum = sys.modules.get("enum")
    if enum is not None and isinstance(value, enum.Enum):
        return default_value(value.value)
    if value is None or isinstance(value, (str, int, float, bool)):
        return value
    if isinstance(value, bytes):
        try:
            return value.decode("utf-8")
        except UnicodeDecodeError:
            return NO_DEFAULT
    if isinstance(value, (list, tuple, set, frozenset)):
        items = [default_value(v) for v in value]
        return NO_DEFAULT if any(i is NO_DEFAULT for i in items) else items
    if isinstance(value, dict):
        items = {str(k): default_value(v) for k, v in value.items()}
        return NO_DEFAULT if any(i is NO_DEFAULT for i in items.values()) else items
    if type(value).__name__ in _FORMATS or type(value).__name__ == "Decimal":
        iso = getattr(value, "isoformat", None)
        return iso() if iso is not None else str(value)
    return NO_DEFAULT


def _enum_schema(values):
    kinds = {_PRIMITIVES.get(type(v)) for v in values}
    out = {"const": values[0]} if len(values) == 1 else {"enum": values}
    if len(kinds) == 1 and None not in kinds:
        out["type"] = kinds.pop()
    return out


def _origin(tp):
    return getattr(tp, "__origin__", None)


def _is_union(tp):
    name = type(tp).__name__
    return name in ("UnionType", "_UnionGenericAlias") or getattr(_origin(tp), "_name", None) == "Union" or name == "Union"


def schema_for(tp, defs=None, mode="validation"):
    """The schema for one annotation. `mode` is "validation" (what is accepted)
    or "serialization" (what is produced)."""
    if defs is None:
        defs = {}
    if tp is None or tp is _NoneType:
        return {"type": "null"}
    if tp in _PRIMITIVES:
        return {"type": _PRIMITIVES[tp]}
    if tp is bytes:
        return {"type": "string", "format": "binary"}
    if isinstance(tp, str) or tp is object or getattr(tp, "_name", None) == "Any":
        return {}
    origin = _origin(tp)
    args = getattr(tp, "__args__", ())
    if hasattr(tp, "__metadata__"):  # Annotated[T, ...]
        out = schema_for(args[0] if args else origin, defs, mode)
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
        options = [schema_for(a, defs, mode) for a in args if a is not _NoneType]
        if len(args) != len(options):
            options.append({"type": "null"})
        return options[0] if len(options) == 1 else {"anyOf": options}
    if getattr(origin, "_name", None) == "Literal" or type(tp).__name__ == "_LiteralGenericAlias":
        return _enum_schema(list(args))
    base = origin or tp
    if base in (list, set, frozenset) or getattr(base, "__name__", "") in ("Sequence", "Iterable", "Collection", "MutableSequence", "AbstractSet"):
        out = {"type": "array", "items": schema_for(args[0], defs, mode) if args else {}}
        if base in (set, frozenset):
            out["uniqueItems"] = True
        return out
    if base is tuple:
        if not args:
            return {"type": "array", "items": {}}
        if len(args) == 2 and args[1] is Ellipsis:
            return {"type": "array", "items": schema_for(args[0], defs, mode)}
        return {"type": "array", "prefixItems": [schema_for(a, defs, mode) for a in args],
                "minItems": len(args), "maxItems": len(args)}
    if base is dict or getattr(base, "__name__", "") in ("Mapping", "MutableMapping"):
        extra = schema_for(args[1], defs, mode) if len(args) == 2 else {}
        return {"type": "object", "additionalProperties": extra or True}
    if isinstance(tp, type):
        enum = sys.modules.get("enum")
        if enum is not None and issubclass(tp, enum.Enum):
            return _enum_schema([m.value for m in tp])
        if hasattr(tp, "model_json_schema"):  # pydantic v2 model
            out = dict(tp.model_json_schema(mode=mode))
            defs.update(out.pop("$defs", {}))
            return out
        fields = getattr(tp, "__dataclass_fields__", None)
        if fields is not None:
            import dataclasses
            hints = _hints(tp)
            props, required = {}, []
            for name, field in fields.items():
                props[name] = schema_for(hints.get(name, field.type), defs, mode)
                if field.default is not dataclasses.MISSING:
                    default = default_value(field.default)
                    if default is not NO_DEFAULT:
                        props[name] = {**props[name], "default": default}
                elif field.default_factory is dataclasses.MISSING:
                    required.append(name)
            out = {"type": "object", "properties": props}
            if required:
                out["required"] = required
            return out
        if hasattr(tp, "__required_keys__"):  # TypedDict
            hints = _hints(tp)
            out = {"type": "object", "properties": {k: schema_for(v, defs, mode) for k, v in hints.items()}}
            if tp.__required_keys__:
                out["required"] = sorted(tp.__required_keys__)
            return out
        name = tp.__name__
        if name in _FORMATS:
            return {"type": "string", "format": _FORMATS[name]}
        if name == "Decimal":
            return {"type": "string"} if mode == "serialization" else {"anyOf": [{"type": "number"}, {"type": "string"}]}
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
    # A bound method whose function was written with functools.wraps (`@wraps(other_method)`)
    # unwraps to a plain function: it is still called without `self`.
    bound = hasattr(fn, "__self__")
    # A decorator written with functools.wraps: the parameters are the wrapped function's.
    while getattr(fn, "__wrapped__", None) is not None and not hasattr(fn, "__signature__"):
        fn = fn.__wrapped__
    explicit = getattr(fn, "__signature__", None)
    if hasattr(explicit, "parameters"):
        # A signature assigned outright (`fn.__signature__ = ...`) is the one callers see,
        # whatever the function's own parameters are (often `*args, **kwargs`).
        params = [p for p in explicit.parameters.values() if p.kind not in (p.VAR_POSITIONAL, p.VAR_KEYWORD)]
        hints = {p.name: p.annotation for p in params if p.annotation is not p.empty}
        if explicit.return_annotation is not explicit.empty:
            hints["return"] = explicit.return_annotation
        return ([p.name for p in params], {p.name: p.default for p in params if p.default is not p.empty},
                {**hints, **_hints(fn)})
    code = fn.__code__
    count = code.co_argcount + code.co_kwonlyargcount
    names = list(code.co_varnames[:count])
    if names and names[0] in ("self", "cls") and (bound or hasattr(fn, "__self__")):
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
            default = default_value(defaults[name])
            if default is not NO_DEFAULT:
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
