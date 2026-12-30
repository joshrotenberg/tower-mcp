"""Equivalence rules: decide whether a port's answer matches the recorded one.

The default is strict structural equality of `{"result" | "error": ..., "events": [...]}`.
Every tolerated difference is a named normaliser. A normaliser rewrites both sides into a common
form; it "fires" when doing so changes the set of differences, and every firing is reported.
Whatever is still different after the last normaliser is a failure.
"""

import copy
import json
import re

from .schema import normalise_schema

MISSING = "<absent>"

LIST_METHODS = {
    "tools/list": "tools",
    "resources/list": "resources",
    "resources/templates/list": "resourceTemplates",
    "prompts/list": "prompts",
}
_KEY_FIELDS = {"tools": "name", "resources": "uri", "resourceTemplates": "uriTemplate", "prompts": "name"}

# Request kinds the harness built to be rejected. Only these may differ in error wording.
REJECTION_KINDS = {
    "invalid-missing", "invalid-type", "invalid-extra", "invalid-shape",
    "unknown-tool", "unknown-resource", "unknown-prompt", "prompt-missing-arg",
}

BUILTIN = ["fixture-path", "server-install-path", "unstable-in-original", "default-isError-false",
           "framework-fingerprint", "server-info", "opaque-cursor", "absent-capability", "schema-cosmetic",
           "validation-error-text", "empty-prompt-arguments"]
_LIST_CAPABILITY = {"tools/list": "tools", "resources/list": "resources",
                    "resources/templates/list": "resources", "prompts/list": "prompts"}
UI_EXTENSION = "io.modelcontextprotocol/ui"
OPT_IN = ["list-order", "trailing-whitespace", "text-json-whitespace"]
SERVER_DIR_TOKEN = "${SERVER_DIR}"


class RulesError(Exception):
    pass


# ----------------------------------------------------------------------------- structural diff

def _is_num(value):
    return isinstance(value, (int, float)) and not isinstance(value, bool)


def same(a, b):
    return not diff(a, b)


def diff(a, b, path="$", out=None, toks=None):
    """List of {"path", "recorded", "port"} for every place the two JSON values differ.

    Numbers compare by value (canonical JSON writes 1.0 as 1); booleans are never numbers.
    The four listing arrays are matched by name / uri so a missing entry reads as missing.
    With `toks` (a list), each entry also carries "tokens": the path in the form visit_path takes.
    """
    out = [] if out is None else out

    def add(sub, sub_toks, recorded, port, note=None):
        entry = {"path": sub, "recorded": recorded, "port": port}
        if note:
            entry["note"] = note
        if toks is not None:
            entry["tokens"] = sub_toks
        out.append(entry)

    def down(token):
        return None if toks is None else [*toks, token]

    if isinstance(a, dict) and isinstance(b, dict):
        for key in list(a) + [k for k in b if k not in a]:
            sub = f"{path}.{key}"
            if key not in b:
                add(sub, down(key), a[key], MISSING)
            elif key not in a:
                add(sub, down(key), MISSING, b[key])
            else:
                diff(a[key], b[key], sub, out, down(key))
    elif isinstance(a, list) and isinstance(b, list):
        key = _keyed(path, a, b)
        if key:
            names_a, names_b = [x[key] for x in a], [x[key] for x in b]
            by_b = {x[key]: x for x in b}
            for item in a:
                sub, token = f"{path}[{key}={item[key]}]", ["=", key, item[key]]
                if item[key] in by_b:
                    diff(item, by_b[item[key]], sub, out, down(token))
                else:
                    add(sub, down(token), item, MISSING)
            for item in b:
                if item[key] not in names_a:
                    add(f"{path}[{key}={item[key]}]", down(["=", key, item[key]]), MISSING, item)
            common_a = [n for n in names_a if n in by_b]
            common_b = [n for n in names_b if n in set(names_a)]
            if common_a != common_b:
                add(path, toks, common_a, common_b, "order differs")
        else:
            for i in range(max(len(a), len(b))):
                sub = f"{path}[{i}]"
                if i >= len(b):
                    add(sub, down(i), a[i], MISSING)
                elif i >= len(a):
                    add(sub, down(i), MISSING, b[i])
                else:
                    diff(a[i], b[i], sub, out, down(i))
    elif _is_num(a) and _is_num(b):
        if a != b:
            add(path, toks, a, b)
    elif type(a) is not type(b) or a != b:
        add(path, toks, a, b)
    return out


def _keyed(path, a, b):
    field = _KEY_FIELDS.get(path.rsplit(".", 1)[-1]) if path.startswith("$.result.") and path.count(".") == 2 else None
    if not field:
        return None
    for items in (a, b):
        names = [x.get(field) if isinstance(x, dict) else None for x in items]
        if any(not isinstance(n, str) for n in names) or len(set(names)) != len(names):
            return None
    return field


# ----------------------------------------------------------------------------- helpers

def outcome_kind(side):
    """`result`, `tool-error` (a result with isError: true) or `rpc-error`."""
    if "error" in side:
        return "rpc-error"
    result = side.get("result")
    if isinstance(result, dict) and result.get("isError") is True:
        return "tool-error"
    return "result"


def map_strings(value, fn, keys=False):
    """Apply `fn` to every string value; with `keys`, to every object key as well."""
    if isinstance(value, str):
        return fn(value)
    if isinstance(value, list):
        return [map_strings(v, fn, keys) for v in value]
    if isinstance(value, dict):
        return {(fn(k) if keys else k): map_strings(v, fn, keys) for k, v in value.items()}
    return value


_PATH_TOKEN = re.compile(r"\.([^.\[\]]+)|\[(\d+|\*)\]")


def parse_path(path):
    """`$.result.content[0].text`, with `*` / `[*]` wildcards and `.$json` to enter JSON held in a string
    (the string keeps its own spelling around the values a rule changes, see `respell`)."""
    if not isinstance(path, str) or not path.startswith("$"):
        raise RulesError(f"JSON path must start with '$': {path!r}")
    tokens, pos = [], 1
    while pos < len(path):
        match = _PATH_TOKEN.match(path, pos)
        if not match:
            raise RulesError(f"cannot parse JSON path {path!r} at offset {pos}")
        key, index = match.groups()
        tokens.append(key if key is not None else ("*" if index == "*" else int(index)))
        pos = match.end()
    if not tokens or tokens[-1] == "$json" or tokens[0] == "$json":
        raise RulesError(f"JSON path {path!r} must select a value inside the message (and inside $json)")
    return tokens


_JSON_WS = " \t\n\r"
_JSON_DECODER = json.JSONDecoder()


def _json_spans(text, i=0, key_start=None):
    """Where each value of the JSON `text` is written: `(start, end, children, key_start)`, with the
    children of an object by key and of an array in order, None for a scalar; `key_start` is where
    the key of an object member begins (None elsewhere). Raises ValueError or IndexError on text
    that is not JSON, or that repeats a key."""
    def blank(i):
        while text[i] in _JSON_WS:
            i += 1
        return i
    start = i = blank(i)
    opener = text[i]
    if opener not in "{[":
        return (start, _JSON_DECODER.raw_decode(text, i)[1], None, key_start), None
    children, i = ({} if opener == "{" else []), blank(i + 1)
    while text[i] not in "}]":
        member = None
        if opener == "{":
            member = i
            key, i = _JSON_DECODER.raw_decode(text, i)
            i = blank(i)
            if not isinstance(key, str) or text[i] != ":" or key in children:
                raise ValueError("not an object")
            i += 1
        (child, _), i = _json_spans(text, i, member), None
        i = blank(child[1])
        if opener == "{":
            children[key] = child
        else:
            children.append(child)
        if text[i] == ",":
            i = blank(i + 1)
        elif text[i] not in "}]":
            raise ValueError("not JSON")
    return (start, i + 1, children, key_start), None


def sort_json_keys(text):
    """JSON `text` with the members of every object in key order and every other character kept
    (each member as it was spelled; the punctuation between members stays where it was).
    Text that is not one JSON object or array is returned as it is."""
    def render(span):
        start, end, children, _ = span
        if not children:
            return text[start:end]
        spans = list(children.values()) if isinstance(children, dict) else children
        firsts = [child[0] if child[3] is None else child[3] for child in spans]
        members = [text[first:child[0]] + render(child) for first, child in zip(firsts, spans)]
        gaps = [text[spans[n][1]:firsts[n + 1]] for n in range(len(spans) - 1)] + [text[spans[-1][1]:end]]
        if isinstance(children, dict):
            members = [member for _, member in sorted(zip(children, members), key=lambda pair: pair[0])]
        return text[start:firsts[0]] + "".join(m + g for m, g in zip(members, gaps))

    try:
        span, _ = _json_spans(text)
        if span[2] is None or text[span[1]:].strip():
            return text
        return text[:span[0]] + render(span) + text[span[1]:]
    except (ValueError, IndexError, TypeError, RecursionError):
        return text


def respell(text, before, after):
    """`text` (JSON that parses to `before`) with the values that differ in `after` replaced, and
    every other character kept.

    A value inside JSON text is masked by parsing the text and changing the parsed value. Writing
    the whole value out again would lose how the text was spelled (indentation, separators, key
    order, `\\uXXXX` escapes, the digits of a number) and so make two differently spelled texts
    equal, which no rule asked for. Only where a rule removed or added a member is the text
    written anew, in one canonical form.
    """
    edits = []

    def walk(span, one, two):
        start, end, children, _ = span
        if isinstance(one, dict) and isinstance(two, dict) and isinstance(children, dict):
            if list(one) != list(two) or set(one) != set(children):
                raise ValueError("members changed")
            for key in one:
                walk(children[key], one[key], two[key])
        elif isinstance(one, list) and isinstance(two, list) and isinstance(children, list):
            if not len(one) == len(two) == len(children):
                raise ValueError("members changed")
            for child, x, y in zip(children, one, two):
                walk(child, x, y)
        elif type(one) is not type(two) or one != two:
            edits.append((start, end, json.dumps(two, ensure_ascii=False)))

    try:
        span, _ = _json_spans(text)
        if text[span[1]:].strip():
            raise ValueError("text after the value")
        walk(span, before, after)
    except (ValueError, IndexError, TypeError, RecursionError):
        return json.dumps(after, sort_keys=True, ensure_ascii=False)
    for start, end, new in sorted(edits, reverse=True):
        text = text[:start] + new + text[end:]
    return text


def visit_path(root, tokens, fn):
    """Call fn(container, key) for every existing location the path selects."""
    def walk(node, i):
        token, last = tokens[i], i == len(tokens) - 1
        if isinstance(token, list):  # ["=", field, value]: the list entry whose field has that value
            keys = [n for n, item in enumerate(node) if isinstance(item, dict) and item.get(token[1]) == token[2]] \
                if isinstance(node, list) else []
        elif isinstance(node, dict):
            keys = list(node) if token == "*" else ([token] if token in node else [])
        elif isinstance(node, list):
            keys = list(range(len(node))) if token == "*" else (
                [token] if isinstance(token, int) and not isinstance(token, bool) and token < len(node) else [])
        else:
            keys = []
        for key in reversed(keys):  # reversed so deleting list items keeps indexes valid
            if last:
                fn(node, key)
            elif tokens[i + 1] == "$json":
                # Step into JSON carried as text; the text keeps its spelling around what changes.
                try:
                    inner = json.loads(node[key]) if isinstance(node[key], str) else None
                except ValueError:
                    inner = None
                if isinstance(inner, (dict, list)):
                    before = copy.deepcopy(inner)
                    walk(inner, i + 2)
                    node[key] = respell(node[key], before, inner)
            else:
                walk(node[key], i + 1)
    walk(root, 0)


def _text_blocks(node, found=None):
    """Every dict carrying text content: `{"type": "text", "text": ...}` blocks and resource contents."""
    found = [] if found is None else found
    if isinstance(node, dict):
        if isinstance(node.get("text"), str) and (node.get("type") == "text" or "uri" in node):
            found.append(node)
        for value in node.values():
            _text_blocks(value, found)
    elif isinstance(node, list):
        for value in node:
            _text_blocks(value, found)
    return found


# ----------------------------------------------------------------------------- normalisers
# Each takes (ctx, recorded, port) as private deep copies and returns a detail string or None.

def n_fixture_path(ctx, a, b):
    def scrub(side):
        def fix(text):
            for real, token in ctx.get("pathTokens", []):
                text = text.replace(real, token)
            return text
        return map_strings(side, fix, keys=True)  # a path may be an object key (a map of files)
    a2, b2 = scrub(a), scrub(b)
    a.clear(), a.update(a2), b.clear(), b.update(b2)
    return "fixture / temp directory paths written as ${FIXTURE} / ${TMPDIR}"


def _dir_pattern(directory):
    """Matches `directory` only as a whole path prefix: followed by a separator or by the end of the path."""
    return re.compile(re.escape(directory) + r"(?![A-Za-z0-9_.~+@%-])")


def _dir_patterns(directories):
    return [_dir_pattern(d) for d in sorted(set(directories or []), key=len, reverse=True)]


def rewrite_dirs(text, directories, cuts=()):
    """`text` with each of `directories` (whole path prefixes only) written as ${SERVER_DIR}, and
    the offsets `cuts` moved to where they are in the new text (one inside a rewritten directory
    moves to its end). Returns (text, cuts)."""
    cuts = list(cuts)
    for pattern in _dir_patterns(directories):
        out, pos, moved, shift = [], 0, list(cuts), 0
        for match in pattern.finditer(text):
            out += [text[pos:match.start()], SERVER_DIR_TOKEN]
            pos = match.end()
            delta = len(SERVER_DIR_TOKEN) - (match.end() - match.start())
            for n, cut in enumerate(cuts):
                if cut >= match.end():
                    moved[n] += delta
                elif cut > match.start():
                    moved[n] = match.start() + shift + len(SERVER_DIR_TOKEN)
            shift += delta
        text, cuts = "".join(out) + text[pos:], moved
    return text, cuts


def _mask_form(ctx, key):
    """The function that writes one side's string the way the `unstable` marks are written:
    fixture and temp paths as ${FIXTURE} / ${TMPDIR}, then that side's own install directory as
    ${SERVER_DIR}. `fixture-path` and `server-install-path` do the same to the whole answer, in
    that order, before the marks are applied; doing it here again changes nothing then, and keeps
    the marks usable when one of the two did not run."""
    directories = (ctx.get("serverDirs") or {}).get(key)
    path_tokens = ctx.get("pathTokens") or []

    def form(text):
        for real, token in path_tokens:
            text = text.replace(real, token)
        return rewrite_dirs(text, directories)[0] if directories else text
    return form


def n_server_install_path(ctx, a, b):
    """The directory each server's own code lives in, written as ${SERVER_DIR}.

    The original and the port are installed in different places, so a stack trace or a message
    that prints the server's own file differs in that prefix and nowhere else. Each side has only
    its own directory replaced: a port that names the ORIGINAL's directory still differs.
    """
    dirs = ctx.get("serverDirs") or {}
    hit = False
    for side, key in ((a, "recorded"), (b, "port")):
        directories = dirs.get(key)
        if not directories:
            continue
        new = map_strings(side, lambda text, d=directories: rewrite_dirs(text, d)[0], keys=True)
        if new != side:
            hit = True
            side.clear(), side.update(new)
    return f"the directory of each server's own code written as {SERVER_DIR_TOKEN}" if hit else None


def _json_type(value):
    if isinstance(value, bool):
        return "boolean"
    if _is_num(value):
        return "number"
    return {str: "string", list: "array", dict: "object", type(None): "null"}.get(type(value), "other")


_TOKEN_CHARS = set("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_.:+-")


def unstable_entries(diffs):
    """Turn the differences between two runs of the ORIGINAL into the exact excuses replay may use.

    A string keeps the prefix and suffix both runs share; only the middle may vary. JSON carried in
    a string is entered, so one changing field does not excuse the rest of the text. Replay compares
    that text character for character, so the marks made for it are tried on the two runs the way
    replay would apply them: if the texts still differ (the order of the keys changed, or how the
    text is spelled), a `jsonKeyOrder` mark is added, and if that is not enough either the text is
    marked as a plain string instead.
    """
    entries = []
    for d in diffs:
        tokens, one, two = d.get("tokens"), d["recorded"], d["port"]
        if tokens is None or d.get("note") == "order differs":
            entries.append({"path": d["path"], "tokens": tokens or [], "order": True})
        elif isinstance(one, str) and one == MISSING or isinstance(two, str) and two == MISSING:
            entries.append({"path": d["path"], "tokens": tokens, "absent": True})
        elif isinstance(one, str) and isinstance(two, str):
            try:
                inner_one, inner_two = json.loads(one), json.loads(two)
            except ValueError:
                inner_one = inner_two = None
            if isinstance(inner_one, (dict, list)) and type(inner_one) is type(inner_two):
                inner = unstable_entries(diff(inner_one, inner_two, d["path"] + ".$json", toks=[*tokens, "$json"]))
                key_order = {"path": d["path"], "tokens": tokens, "jsonKeyOrder": True}
                found = next((marks for marks in (inner, [key_order, *inner])
                              if _marks_cover(marks, len(tokens), one, two)), None)
                if found is not None:
                    entries += found
                    continue
            prefix = 0
            while prefix < min(len(one), len(two)) and one[prefix] == two[prefix]:
                prefix += 1
            suffix = 0
            while suffix < min(len(one), len(two)) - prefix and one[-1 - suffix] == two[-1 - suffix]:
                suffix += 1
            # Two runs seconds apart share the leading digits of a clock; widen the unstable
            # middle to the whole token (timestamp, id, number) so a later replay still fits.
            while prefix and one[prefix - 1] in _TOKEN_CHARS:
                prefix -= 1
            while suffix and one[len(one) - suffix] in _TOKEN_CHARS:
                suffix -= 1
            entries.append({"path": d["path"], "tokens": tokens, "prefix": one[:prefix],
                            "suffix": one[len(one) - suffix:]})
        else:
            entries.append({"path": d["path"], "tokens": tokens, "type": sorted({_json_type(one), _json_type(two)})})
    return entries


def _marks_cover(marks, depth, one, two):
    """Do `marks` (made for the string at token depth `depth`) make the two strings equal when
    they are applied the way replay applies them?"""
    if any(entry.get("order") for entry in marks):
        return False
    local = [{**entry, "tokens": ["text", *entry["tokens"][depth:]]} for entry in marks]
    sides = [{"text": one}, {"text": two}]
    for side in sides:
        apply_unstable(local, side)
    return sides[0] == sides[1]


def _json_depth(entry):
    return sum(1 for token in entry["tokens"] if token == "$json")


def apply_unstable(entries, side, form=None):
    """Mask on one side what the marks of a session say may vary. `form` writes a string the way
    the marks are written (see `_mask_form`); a string is tested, and left, in that form.

    Marks on a text are applied before the marks inside the JSON it holds, and a mark on the whole
    string before `jsonKeyOrder`: every one of them describes the answer of run 1 as it was."""
    def mask(entry):
        def apply(node, key):
            value = node[key]
            if entry.get("absent"):
                del node[key]
            elif entry.get("jsonKeyOrder"):
                if isinstance(value, str):
                    node[key] = sort_json_keys(value)
            elif "prefix" in entry:
                prefix, suffix = entry["prefix"], entry["suffix"]
                if isinstance(value, str):
                    value = form(value) if form else value
                    if len(value) >= len(prefix) + len(suffix) and value.startswith(prefix) \
                            and value.endswith(suffix):
                        node[key] = prefix + "<unstable>" + suffix
            elif _json_type(value) in entry.get("type", []):
                node[key] = "<unstable>"
        return apply

    ordered = sorted(entries, key=lambda e: (_json_depth(e), 1 if e.get("jsonKeyOrder") else 0))
    for entry in ordered:
        if entry.get("order") or not entry["tokens"]:
            continue  # a listing whose order changes between runs is not excused here
        visit_path(side, entry["tokens"], mask(entry))


def n_unstable_in_original(ctx, a, b):
    entries = ctx.get("unstable") or []
    if not entries:
        return None
    apply_unstable(entries, a, _mask_form(ctx, "recorded"))
    apply_unstable(entries, b, _mask_form(ctx, "port"))
    return "differs between two runs of the original: " + ", ".join(e["path"] for e in entries)


def n_default_is_error_false(ctx, a, b):
    hit = False
    for side in (a, b):
        result = side.get("result")
        if isinstance(result, dict) and result.get("isError") is False:
            del result["isError"]
            hit = True
    return "isError: false is the default; one side spells it out" if hit else None


def n_empty_prompt_arguments(ctx, a, b):
    """prompts/list only: `arguments: []` on a prompt equals no `arguments` key."""
    if ctx.get("method") != "prompts/list":
        return None
    hit = False
    for side in (a, b):
        prompts = (side.get("result") or {}).get("prompts")
        for prompt in prompts if isinstance(prompts, list) else []:
            if isinstance(prompt, dict) and prompt.get("arguments") == []:
                del prompt["arguments"]
                hit = True
    return "a prompt with no arguments: one side writes arguments: [], the other omits the key" if hit else None


def _is_fastmcp_key(key):
    return isinstance(key, str) and key.lstrip("_").lower().startswith("fastmcp")


def _strip_fingerprints(node, found, in_schema=False):
    if isinstance(node, list):
        for item in node:
            _strip_fingerprints(item, found, in_schema)
        return
    if not isinstance(node, dict):
        return
    meta = node.get("_meta")
    if isinstance(meta, dict):
        mine = [k for k in meta if _is_fastmcp_key(k)]
        for key in mine:
            del meta[key]
            found.add(f"_meta.{key}")
        if mine and not meta:
            del node["_meta"]
    if in_schema:
        for key in [k for k in node if isinstance(k, str) and k.startswith("x-fastmcp-")]:
            del node[key]
            found.add(key)
    for key, value in node.items():
        _strip_fingerprints(value, found, in_schema or key in ("inputSchema", "outputSchema"))


def n_framework_fingerprint(ctx, a, b):
    """Marks a framework leaves on the wire that say nothing about the server itself."""
    found = set()
    for side in (a, b):
        result = side.get("result")
        _strip_fingerprints(result, found)
        if not isinstance(result, dict):
            continue
        if ctx["method"] == "tools/list":
            for tool in result.get("tools") or []:
                # The TypeScript SDK writes the default out on every tool.
                if isinstance(tool, dict) and tool.get("execution") == {"taskSupport": "forbidden"}:
                    del tool["execution"]
                    found.add("execution.taskSupport: forbidden")
        if ctx["method"] == "initialize" and ctx.get("originalHasUiResources") is False:
            caps = result.get("capabilities")
            ext = caps.get("extensions") if isinstance(caps, dict) else None
            if isinstance(ext, dict) and ext.get(UI_EXTENSION) == {}:
                del ext[UI_EXTENSION]
                if not ext:
                    del caps["extensions"]
                found.add(f"capabilities.extensions[{UI_EXTENSION}] without any ui:// resource")
    return "ignored: " + ", ".join(sorted(found)) if found else None


def _unknown_tool_shape(side, tool):
    """The answer with the tool's name blanked, to compare against the answer for a tool that does not exist."""
    body = {k: side[k] for k in ("result", "error") if k in side}
    return json.dumps(map_strings(body, lambda text: text.replace(tool, "<tool>")), sort_keys=True)


def rejects_as_unknown_tool(ctx, a, b):
    """(recorded, port): does each side answer this call the way it answers an unknown tool?"""
    shapes, tool = ctx.get("unknownTool"), ctx.get("tool")
    if not shapes or not isinstance(tool, str) or not ctx["kind"].startswith("invalid-"):
        return False, False
    return (_unknown_tool_shape(a, tool) == shapes.get("recorded"),
            _unknown_tool_shape(b, tool) == shapes.get("port"))


def n_server_info(ctx, a, b):
    if ctx["method"] != "initialize":
        return None
    ra, rb = a.get("result"), b.get("result")
    if not isinstance(ra, dict) or not isinstance(rb, dict):
        return None
    notes = []
    info_a, info_b = ra.get("serverInfo"), rb.get("serverInfo")
    if isinstance(info_a, dict) and isinstance(info_b, dict):
        extra = [k for k in info_b if k not in info_a and k not in ("name", "version")]
        for key in extra:
            del info_b[key]
        if extra:
            notes.append(f"port serverInfo has extra fields {sorted(extra)}")
    caps_a, caps_b = ra.get("capabilities"), rb.get("capabilities")
    if isinstance(caps_a, dict) and isinstance(caps_b, dict):
        more = []
        rb["capabilities"] = _prune_superset(caps_a, caps_b, "capabilities", more)
        if more:
            notes.append("port advertises more: " + ", ".join(more))
    return "; ".join(notes) or None


def _prune_superset(a, b, path, more):
    """Cut `b` down to `a` wherever `b` only adds capability; leave genuine differences in place."""
    if isinstance(a, dict) and isinstance(b, dict):
        out = {}
        for key, value in b.items():
            if key in a:
                out[key] = _prune_superset(a[key], value, f"{path}.{key}", more)
            else:
                more.append(f"{path}.{key}")
        return out
    if a is False and b is True:
        more.append(f"{path} (false -> true)")
        return False
    return b


def n_opaque_cursor(ctx, a, b):
    if ctx["method"] not in LIST_METHODS:
        return None
    ra, rb = a.get("result"), b.get("result")
    if isinstance(ra, dict) and isinstance(rb, dict) and \
            isinstance(ra.get("nextCursor"), str) and isinstance(rb.get("nextCursor"), str):
        ra["nextCursor"] = rb["nextCursor"] = "<cursor>"
        return "nextCursor is opaque; both sides returned one"
    return None


def n_absent_capability(ctx, a, b):
    field = LIST_METHODS.get(ctx["method"])
    advertised = ctx.get("originalCapabilities")
    if not field or not isinstance(advertised, dict) or _LIST_CAPABILITY[ctx["method"]] in advertised:
        return None  # an original that advertises the capability must be matched exactly
    err, rb = a.get("error"), b.get("result")
    if isinstance(err, dict) and err.get("code") == -32601 and isinstance(rb, dict) \
            and rb.get(field) == [] and set(rb) <= {field, "_meta"} and not rb.get("_meta"):
        b.pop("result")
        b["error"] = copy.deepcopy(err)
        return f"original answers {ctx['method']} with -32601 (not supported); port answers an empty list"
    return None


def n_schema_cosmetic(ctx, a, b):
    if ctx["method"] != "tools/list":
        return None
    try:
        tools_a = {t["name"]: t for t in a["result"]["tools"]}
        tools_b = {t["name"]: t for t in b["result"]["tools"]}
    except (KeyError, TypeError):
        return None
    touched = []
    for name, tool_a in tools_a.items():
        tool_b = tools_b.get(name)
        if not isinstance(tool_b, dict):
            continue
        for key in ("inputSchema", "outputSchema"):
            sa, sb = tool_a.get(key), tool_b.get(key)
            if isinstance(sa, dict) and isinstance(sb, dict) and diff(sa, sb):
                tool_a[key], tool_b[key] = normalise_schema(sa), normalise_schema(sb)
                touched.append(f"{name}.{key}")
    return "schemas compared in normal form: " + ", ".join(touched) if touched else None


def n_text_json_whitespace(ctx, a, b):
    blocks_a, blocks_b = _text_blocks(a), _text_blocks(b)
    if len(blocks_a) != len(blocks_b):
        return None
    count = 0
    for block_a, block_b in zip(blocks_a, blocks_b):
        if block_a["text"] == block_b["text"]:
            continue
        try:
            value_a, value_b = json.loads(block_a["text"]), json.loads(block_b["text"])
        except ValueError:
            continue
        if isinstance(value_a, (dict, list)) and same(value_a, value_b):
            block_a["text"] = block_b["text"] = json.dumps(value_a, sort_keys=True, ensure_ascii=False)
            count += 1
    return f"{count} text block(s) hold equal JSON spelled differently" if count else None


def n_validation_error_text(ctx, a, b):
    if ctx["kind"] not in REJECTION_KINDS:
        return None
    kind_a, kind_b = outcome_kind(a), outcome_kind(b)
    if kind_a != kind_b or kind_a == "result":
        return None
    unknown_a, unknown_b = rejects_as_unknown_tool(ctx, a, b)
    if unknown_a != unknown_b:
        return None  # "no such tool" and "bad arguments" are different rejections
    if kind_a == "rpc-error":
        ea, eb = a["error"], b["error"]
        if not isinstance(ea, dict) or not isinstance(eb, dict) or ea.get("code") != eb.get("code"):
            return None
        for err in (ea, eb):
            err["message"] = "<rejection-message>"
            err.pop("data", None)
        return f"both reject with JSON-RPC error {ea.get('code')}; wording differs ({ctx['kind']})"
    ca, cb = a["result"].get("content"), b["result"].get("content")
    for content in (ca, cb):
        if not isinstance(content, list) or not content or any(
                not isinstance(c, dict) or c.get("type") != "text" or set(c) - {"type", "text"} for c in content):
            return None
    a["result"]["content"] = b["result"]["content"] = [{"type": "text", "text": "<rejection-message>"}]
    return f"both reject with isError: true; wording differs ({ctx['kind']})"


def n_list_order(ctx, a, b):
    field = LIST_METHODS.get(ctx["method"])
    if not field:
        return None
    key = _KEY_FIELDS[field]
    for side in (a, b):
        items = side.get("result", {}).get(field) if isinstance(side.get("result"), dict) else None
        if isinstance(items, list) and all(isinstance(i, dict) and isinstance(i.get(key), str) for i in items):
            items.sort(key=lambda i: i[key])
    return f"{field} compared without regard to order"


def n_trailing_whitespace(ctx, a, b):
    for side in (a, b):
        for block in _text_blocks(side):
            block["text"] = "\n".join(line.rstrip() for line in block["text"].split("\n")).rstrip()
    return "trailing whitespace in text blocks ignored"


_NORMALISERS = {
    "fixture-path": n_fixture_path,
    "server-install-path": n_server_install_path,
    "unstable-in-original": n_unstable_in_original,
    "default-isError-false": n_default_is_error_false,
    "framework-fingerprint": n_framework_fingerprint,
    "server-info": n_server_info,
    "opaque-cursor": n_opaque_cursor,
    "absent-capability": n_absent_capability,
    "schema-cosmetic": n_schema_cosmetic,
    "text-json-whitespace": n_text_json_whitespace,
    "validation-error-text": n_validation_error_text,
    "empty-prompt-arguments": n_empty_prompt_arguments,
    "list-order": n_list_order,
    "trailing-whitespace": n_trailing_whitespace,
}


# ----------------------------------------------------------------------------- rules.json

_SCOPE_KEYS = ("methods", "tools", "kinds", "labels")
_SECTIONS = {
    "volatile": {"name", "regex", "path", "reason", *_SCOPE_KEYS},
    "ignore": {"path", "reason", *_SCOPE_KEYS},
    "kindMismatch": {"recorded", "port", "reason", *_SCOPE_KEYS},
    "notifications": {"mode", "notificationMethods", "reason", *_SCOPE_KEYS},
    "skip": {"reason", *_SCOPE_KEYS},
    "enable": {"normaliser", "reason", *_SCOPE_KEYS},
}
_OUTCOMES = ("result", "tool-error", "rpc-error")


def load_rules(raw):
    """Validate a rules.json document. Every entry needs a written reason; anything unknown is refused."""
    raw = raw or {}
    if not isinstance(raw, dict):
        raise RulesError("rules.json must be an object")
    rules = {}
    for section, entries in raw.items():
        if section.startswith("$") or section == "comment":
            continue
        if section not in _SECTIONS:
            raise RulesError(f"unknown rules.json section {section!r} (known: {sorted(_SECTIONS)})")
        if not isinstance(entries, list):
            raise RulesError(f"rules.json {section!r} must be a list")
        for i, entry in enumerate(entries):
            where = f"rules.json {section}[{i}]"
            if not isinstance(entry, dict):
                raise RulesError(f"{where} must be an object")
            unknown = set(entry) - _SECTIONS[section]
            if unknown:
                raise RulesError(f"{where} has unknown keys {sorted(unknown)}")
            reason = entry.get("reason")
            if not isinstance(reason, str) or len(reason.strip()) < 10:
                raise RulesError(f"{where} needs a written \"reason\" (at least a short sentence)")
            for key in _SCOPE_KEYS:
                if key in entry and key != "labels" and not (
                        isinstance(entry[key], list) and all(isinstance(v, str) for v in entry[key])):
                    raise RulesError(f"{where}.{key} must be a list of strings")
            if "labels" in entry:
                try:
                    re.compile(entry["labels"])
                except (re.error, TypeError) as exc:
                    raise RulesError(f"{where}.labels is not a regular expression: {exc}") from None
            if section == "volatile":
                if not isinstance(entry.get("name"), str) or not entry["name"]:
                    raise RulesError(f"{where} needs a \"name\"")
                if ("regex" in entry) == ("path" in entry):
                    raise RulesError(f"{where} needs exactly one of \"regex\" or \"path\"")
                if "regex" in entry:
                    try:
                        re.compile(entry["regex"])
                    except (re.error, TypeError) as exc:
                        raise RulesError(f"{where}.regex: {exc}") from None
                else:
                    parse_path(entry["path"])
            elif section == "ignore":
                parse_path(entry.get("path"))
            elif section == "kindMismatch":
                if entry.get("recorded") not in _OUTCOMES or entry.get("port") not in _OUTCOMES \
                        or entry["recorded"] == entry["port"]:
                    raise RulesError(f"{where} needs different \"recorded\" and \"port\" from {_OUTCOMES}")
                if not entry.get("kinds") or set(entry["kinds"]) - REJECTION_KINDS:
                    raise RulesError(f"{where}.kinds must list request kinds from {sorted(REJECTION_KINDS)}; "
                                     "a valid call may never change outcome kind")
            elif section == "notifications":
                if entry.get("mode") not in ("unordered", "presence", "ignore"):
                    raise RulesError(f"{where}.mode must be unordered, presence or ignore")
            elif section == "skip":
                if not any(k in entry for k in _SCOPE_KEYS):
                    raise RulesError(f"{where} must be scoped (labels, tools, methods or kinds)")
            elif section == "enable":
                if entry.get("normaliser") not in OPT_IN:
                    raise RulesError(f"{where}.normaliser must be one of {OPT_IN}")
        rules[section] = entries
    return rules


def in_scope(entry, ctx):
    if "methods" in entry and ctx["method"] not in entry["methods"]:
        return False
    if "tools" in entry and ctx.get("tool") not in entry["tools"]:
        return False
    if "kinds" in entry and ctx["kind"] not in entry["kinds"]:
        return False
    if "labels" in entry and not re.search(entry["labels"], ctx["label"]):
        return False
    return True


def skip_reason(rules, ctx):
    for entry in rules.get("skip", []):
        if in_scope(entry, ctx):
            return entry["reason"]
    return None


def _rule_steps(rules, ctx):
    """Per-server rules as (name, reason, function) steps, in the order they run."""
    steps = []
    for entry in rules.get("volatile", []):
        if not in_scope(entry, ctx):
            continue
        token = f"<{entry['name']}>"
        if "regex" in entry:
            pattern = re.compile(entry["regex"])

            def step(ctx, a, b, pattern=pattern, token=token):
                for side in (a, b):
                    new = map_strings(side, lambda s: pattern.sub(token, s))
                    side.clear(), side.update(new)
                return f"text matching /{pattern.pattern}/ masked"
        else:
            tokens = parse_path(entry["path"])

            def step(ctx, a, b, tokens=tokens, token=token, path=entry["path"]):
                for side in (a, b):
                    visit_path(side, tokens, lambda node, key: node.__setitem__(key, token))
                return f"value at {path} masked"
        steps.append((f"volatile:{entry['name']}", entry["reason"], step))
    for entry in rules.get("ignore", []):
        if not in_scope(entry, ctx):
            continue
        tokens = parse_path(entry["path"])

        def step(ctx, a, b, tokens=tokens, path=entry["path"]):
            for side in (a, b):
                visit_path(side, tokens, lambda node, key: node.__delitem__(key))
            return f"{path} removed from both sides"
        steps.append((f"ignore:{entry['path']}", entry["reason"], step))
    for entry in rules.get("notifications", []):
        if not in_scope(entry, ctx):
            continue

        def step(ctx, a, b, entry=entry):
            methods = entry.get("notificationMethods")
            for side in (a, b):
                events = side.get("events", [])
                hit = [e for e in events if methods is None or e.get("method") in methods]
                rest = [e for e in events if not (methods is None or e.get("method") in methods)]
                if entry["mode"] == "ignore":
                    hit = []
                elif entry["mode"] == "presence":
                    hit = [{"type": t, "method": m} for t, m in sorted({(e.get("type"), e.get("method")) for e in hit})]
                else:
                    hit = sorted(hit, key=lambda e: json.dumps(e, sort_keys=True))
                    rest = sorted(rest, key=lambda e: json.dumps(e, sort_keys=True)) if methods is None else rest
                side["events"] = rest + hit
            scope = ", ".join(methods) if methods else "all notifications"
            return f"{scope}: {entry['mode']}"
        steps.append((f"notifications:{entry['mode']}", entry["reason"], step))
    for entry in rules.get("enable", []):
        if in_scope(entry, ctx):
            steps.append((entry["normaliser"], entry["reason"], _NORMALISERS[entry["normaliser"]]))
    return steps


def _kind_mismatch_step(rules, ctx):
    def step(ctx, a, b):
        kind_a, kind_b = outcome_kind(a), outcome_kind(b)
        if kind_a == kind_b:
            return None
        for entry in rules.get("kindMismatch", []):
            if in_scope(entry, ctx) and entry["recorded"] == kind_a and entry["port"] == kind_b:
                for key in ("result", "error"):
                    b.pop(key, None)
                    if key in a:
                        b[key] = copy.deepcopy(a[key])
                step.reason = entry["reason"]
                return f"original answers {kind_a}, port answers {kind_b} ({ctx['kind']})"
        return None
    step.reason = None
    return step


# ----------------------------------------------------------------------------- the comparison

def compare(recorded, port, ctx, rules=None, tokens=False):
    """Compare one exchange.

    `recorded` / `port`: {"result" | "error": ..., "events": [...]}.
    `ctx`: {"method", "kind", "label", "tool", "pathTokens"} plus, from the session, "unstable",
    "originalCapabilities", "originalHasUiResources", "unknownTool" and "serverDirs"
    ({"recorded": [...], "port": [...]}: where each server's own code is installed).
    Returns {"verdict": "pass" | "fail", "exact": bool, "normalisers": [...], "diffs": [...]}.
    A normaliser that came from rules.json is marked "waiver": true.
    """
    rules = rules or {}
    first, second = copy.deepcopy(recorded), copy.deepcopy(port)
    first.setdefault("events", []), second.setdefault("events", [])
    exact = not diff(first, second)

    # Built-in rules first, so a hand-written rule is only ever charged for what they do not cover.
    steps = [(name, None, _NORMALISERS[name], False) for name in BUILTIN]
    steps += [(name, reason, fn, True) for name, reason, fn in _rule_steps(rules, ctx)]
    steps.append(("error-kind", None, _kind_mismatch_step(rules, ctx), True))

    def run(without=()):
        a, b = first, second
        remaining = diff(a, b, toks=[])
        fired = []
        for index, (name, reason, fn, waiver) in enumerate(steps):
            if not remaining:
                break
            if index in without:
                continue
            a2, b2 = copy.deepcopy(a), copy.deepcopy(b)
            detail = fn(ctx, a2, b2)
            if detail is None:
                continue
            after = diff(a2, b2, toks=[])
            # A normaliser is reported whenever it changes what differs, even if another one is
            # needed to finish the job (a text holding both a temp path and a timestamp).
            if after != remaining:
                entry = {"name": name, "detail": detail, "differencesRemoved": len(remaining) - len(after),
                         "index": index}
                reason = reason or getattr(fn, "reason", None)
                if reason:
                    entry["reason"] = reason
                if waiver:
                    entry["waiver"] = True
                fired.append(entry)
            if len(after) <= len(remaining):
                a, b, remaining = a2, b2, after
        return a, b, remaining, fired

    def outcome(remaining):
        return [(d["path"], d.get("note")) for d in remaining]

    a, b, remaining, fired = run()
    # A hand-written rule counts as a waiver only if the answer would not match without it.
    # (Checked with every rule that did not fire switched off too, so writing a rule twice
    # cannot make each copy look dispensable.)
    waived = [e["index"] for e in fired if e.get("waiver")]
    idle = [i for i in waived if outcome(run(without=(i,))[2]) == outcome(remaining)]
    silent = [i for i, step in enumerate(steps) if step[3] and i not in waived]
    if idle and outcome(run(without=[*idle, *silent])[2]) == outcome(remaining):
        fired = [e for e in fired if e["index"] not in idle]
    for entry in fired:
        del entry["index"]

    if not tokens:
        for d in remaining:
            d.pop("tokens", None)
    if remaining and outcome_kind(a) != outcome_kind(b):
        remaining.insert(0, {
            "path": "$", "recorded": outcome_kind(a), "port": outcome_kind(b),
            "note": "outcome kind differs (result / tool-error / rpc-error); never forgiven without a kindMismatch rule",
        })
    elif remaining:
        unknown_a, unknown_b = rejects_as_unknown_tool(ctx, a, b)
        if unknown_a != unknown_b:
            remaining.insert(0, {
                "path": "$", "recorded": "unknown tool" if unknown_a else "arguments rejected",
                "port": "unknown tool" if unknown_b else "arguments rejected",
                "note": "one side rejects the arguments, the other says the tool does not exist",
            })
    return {"verdict": "fail" if remaining else "pass", "exact": exact, "normalisers": fired, "diffs": remaining}
