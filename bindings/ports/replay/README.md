# replay: record / replay / diff for ported MCP servers

Decides whether a port "passes a recorded replay against its original". The harness drives both
servers as black boxes (stdio JSON-RPC, or streamable HTTP when the entry has a `url`), needs only
the Python 3.10+ standard library, and does not import `tower_mcp`.

```
python bindings/ports/replay/replay.py <command> ...     # from anywhere
cd bindings/ports && python -m replay <command> ...      # same thing
```

| Command | What it does | Exit code |
|---|---|---|
| `record --server-json E --out S [--fixture D] [--cases C] [--timeout 30]` | Runs the ORIGINAL and writes the session `S` | 0, or 1 if any request got no response |
| `replay --server-json E --session S --out R [--fixture D] [--rules J] [--timeout 30]` | Runs the PORT with the same requests, compares, writes `R` | 0 pass, 1 any unexplained difference |
| `selftest [--keep DIR] [--http-port 8401]` | Proves the harness on the two sample servers | 0 only if every expectation holds |
| `loc --original A --port B [--json]` | Lines added / removed between two files or directories | 0 |
| `report.py [--verify] [--root DIR] [--out DIR]` | Writes `bindings/ports/STATUS.json` and `STATUS.md` | 0 |

Exit code 2 means the harness could not run (bad entry, bad `rules.json`, bad `cases.json`).

Tests: `cd bindings/ports/replay && python -m unittest` (standard library only; uses port 8410).
Selftest setup, once: `uv venv .venv && uv pip install -p .venv/bin/python fastmcp` here, and
`npm install` in `samples/node/` (both git-ignored).

## Server entry (`--server-json`)

```json
{"command": "python", "args": ["${ENTRY_DIR}/server.py"], "env": {"API_BASE": "http://127.0.0.1:8450"},
 "cwd": ".", "url": "http://127.0.0.1:8420/mcp", "readyTimeoutSec": 30, "timeoutSec": 30}
```

- `command` + `args` only: stdio. With `url`: streamable HTTP; if `command` is also given it is
  started first and the harness waits for the port to accept connections. `headers` adds HTTP headers.
- Tokens replaced in every string of the entry and in request arguments:
  `${FIXTURE}` (the fresh fixture copy), `${TMPDIR}` (a private temp directory), `${ENTRY_DIR}`
  (directory of the entry file).
- Each run copies `--fixture` into a new temp directory (empty if no fixture is given), exports its
  path as `REPLAY_FIXTURE`, sets `TMPDIR` next to it, and uses the copy as the working directory
  unless `cwd` is set (relative to the entry file). Both are deleted afterwards, so file effects
  are identical for the original and the port.
- Server stderr goes to `<out>.stderr.log`. Every process started is killed by process group.

## What `record` sends

1. `initialize` with protocol `2025-11-25` (then `2025-06-18`, `2025-03-26`, `2024-11-05` if the
   server answers with an error; a server that answers with another version is accepted as is),
   client capabilities `roots`, `sampling`, `elicitation`; then `notifications/initialized`.
2. `logging/setLevel debug` if the server advertises `logging`; `ping`.
3. `tools/list`, `resources/list`, `resources/templates/list`, `prompts/list`, following `nextCursor`.
4. `$sequence` calls from `cases.json`, in order.
5. For every tool: each case from `cases.json`, then the auto-generated valid cases (required
   properties only; every property), then the invalid calls: one with the first required property
   left out (`invalid-missing`), one with a property given a value of the wrong JSON type
   (`invalid-type`; two of them when nothing is required). If the schema declares nothing to
   violate, an undeclared argument (`invalid-extra`) and `arguments` as a string (`invalid-shape`)
   make up the two. Every call carries `_meta.progressToken`.
6. One call of a tool that does not exist (`unknown-tool`).
7. Every listed resource read; every template read with the URIs in `$resources` or with each
   variable set to `replay`; one unknown URI (`unknown-resource`).
8. Every prompt with required arguments only and with every argument (plus `$prompts` cases); one
   with the first required argument left out (`prompt-missing-arg`); one unknown prompt.
9. `ping`.

While a request is pending the harness records every notification and answers server requests
with fixed replies: `roots/list` (the fixture directory), `sampling/createMessage` (the text
`replay sampled text`), `elicitation/create` (accept, content synthesised from the requested
schema), `ping`.

### `cases.json`

Auto-generation is the fallback so that no tool is skipped; it knows types, `enum`, `const`,
`default`, `examples`, `format`, `minimum` / `maximum` / `multipleOf`, `minLength` / `maxLength`,
`minItems`, `required`, local `$ref`, `anyOf` / `oneOf` / `allOf`. It cannot know that a string
must name an existing row, so write cases wherever the interesting behaviour needs real values.

```json
{
  "add": [{"args": {"a": 2, "b": 40}, "note": "plain sum"}],
  "delete_everything": {"cases": [{"args": {"confirm": false}, "note": "dry run"}], "auto": false},
  "$sequence": [{"tool": "create_note", "args": {"title": "t"}, "note": "state the later calls need"}],
  "$resources": {"notes://{name}": ["notes://notes"]},
  "$prompts": {"review": [{"args": {"code": "x = 1"}, "note": "short"}]}
}
```

`"auto": false` drops the auto-generated valid calls for that tool (it must then have at least one
case); the invalid calls are always sent and are derived from the first valid case. A tool name the
server does not list is an error.

## Session format (`session.jsonl`)

One JSON object per line.

```json
{"type": "header", "formatVersion": 1, "entry": {...}, "transport": "stdio", "fixture": true, "cases": true, "recordedAt": "..."}
{"type": "exchange", "seq": 1, "label": "initialize:2025-11-25", "kind": "protocol",
 "request": {"method": "initialize", "params": {...}}, "response": {"result": {...}}, "events": [], "elapsedMs": 12.3}
{"type": "notify", "seq": 2, "request": {"method": "notifications/initialized"}}
{"type": "exchange", "seq": 9, "label": "tools/call:add:valid:0", "kind": "valid", "note": "plain sum",
 "request": {"method": "tools/call", "params": {"name": "add", "arguments": {"a": 2, "b": 40}, "_meta": {"progressToken": "replay-9"}}},
 "response": {"result": {...}}, "events": [{"type": "notification", "method": "notifications/progress", "params": {...}}]}
{"type": "footer", "exchanges": 38, "byKind": {...}, "failures": []}
```

- `response` is `{"result": ...}`, `{"error": ...}` or `{"failure": "no response within 30s"}`.
- `events` are the notifications (`"type": "notification"`) and server requests (`"type": "request"`)
  received while that request was pending, in arrival order.
- `kind` is one of `protocol`, `list`, `valid`, `invalid-missing`, `invalid-type`, `invalid-extra`,
  `invalid-shape`, `unknown-tool`, `unknown-resource`, `unknown-prompt`, `prompt-missing-arg`.
- Request parameters keep `${FIXTURE}` tokens; in responses the run's fixture and temp paths are
  written as `${FIXTURE}` / `${TMPDIR}`. Nothing else is rewritten.

## Equivalence rules

The compared value is `{"result" | "error": ..., "events": [...]}`. The default is structural
equality of all of it: same keys, same values, same array order. Numbers compare by value
(canonical JSON writes `1.0` as `1`); `true` is never `1`; `null` is never "absent". The four
listing arrays are matched by `name` / `uri` / `uriTemplate` so a missing entry is reported as
missing, and a different order is still a difference.

`_meta`, `structuredContent`, `isError` (including `false` versus absent), content block order and
types, resource `mimeType`, prompt roles, tool `description` / `title` / `annotations`, error codes,
and the text of every tool-authored error are exact.

A difference is tolerated only by a named normaliser. A normaliser rewrites both sides into a
common form; it fires when that changes what differs. Every firing is written to the result
(`requests[].normalisers`, with a detail and, for per-server rules, the written reason) and counted
in `summary.normalisers`. What still differs after the last one is a failure.

### Outcome kinds

| Recorded \ Port | `result` | `tool-error` (`isError: true`) | `rpc-error` |
|---|---|---|---|
| `result` | compare | FAIL | FAIL |
| `tool-error` | FAIL | compare; text may differ only under `validation-error-text` | FAIL |
| `rpc-error` | FAIL (except `absent-capability`) | FAIL | compare; `code` must be equal; message may differ only under `validation-error-text` |

A cell marked FAIL can be turned into a pass only by a `kindMismatch` rule, and only for request
kinds the harness built to be rejected, never for a `valid` call.

### Built-in normalisers

| Name | Applies to | Tolerates | Still required |
|---|---|---|---|
| `fixture-path` | everything | this run's fixture / temp path where the recording says `${FIXTURE}` / `${TMPDIR}` | the rest of the string |
| `server-info` | `initialize` | extra `serverInfo` fields in the port; capabilities the port adds (a new key, or `false` becoming `true`) | `serverInfo.name`, `serverInfo.version`, `instructions`, `protocolVersion` equal; every recorded capability present in the port |
| `schema-cosmetic` | `inputSchema` / `outputSchema` in `tools/list` | schemas whose normal forms are identical (below) | types, required sets, enums, defaults, descriptions, constraints, hand-written titles, property sets |
| `validation-error-text` | requests of kind `invalid-*`, `unknown-*`, `prompt-missing-arg` | the wording of the rejection: the text blocks of an `isError` result, or `message` / `data` of a JSON-RPC error | same outcome kind; same error `code`; every other field |
| `text-json-whitespace` | text content blocks and resource `text` | two texts that both parse as a JSON object or array with equal values | the parsed values; plain text and JSON scalars stay exact |
| `absent-capability` | the four list methods | original answers `-32601`, port answers an empty list | the port's list is empty and has no cursor |
| `opaque-cursor` | the four list methods | the value of `nextCursor` when both sides return one (replay continues with the port's cursor) | both have a cursor or neither; page contents |

`validation-error-text` never applies to a `valid` call, so a message the server author wrote
(`raise ToolError("...")`, `throw new Error("...")`) must match character for character.

Schema normal form (`schema.py`): local `$ref`s inlined and `$defs` / `definitions` dropped;
`$schema`, `$id`, `$comment` dropped; a `title` dropped when it sits at the root, on an inlined
definition, or equals its property name ignoring case and separators (`"a": {"title": "A"}`), and
kept otherwise; boolean `additionalProperties` dropped; `required` sorted; empty `required` and
empty `properties` dropped; `anyOf` / `oneOf` branches sorted; an `anyOf` of bare `{"type": T}`
branches written as a `type` list. Everything else is data and is compared as is.

### `rules.json` (per server)

Every entry needs a `reason` of at least a short sentence; unknown sections, keys or normaliser
names stop the run with exit code 2. Entries can be scoped with `methods` (list), `tools` (list of
tool names, for `tools/call`), `kinds` (list) and `labels` (regular expression on the label).

```json
{
  "volatile": [
    {"name": "timestamp", "regex": "\\d{4}-\\d\\d-\\d\\dT[\\d:.]+Z", "reason": "created_at is the wall clock"},
    {"name": "id", "path": "$.result.structuredContent.items[*].id", "tools": ["create"], "reason": "uuid4 per call"},
    {"name": "pid", "path": "$.result.content[0].text.$json.pid", "reason": "process id inside JSON text"}
  ],
  "ignore": [
    {"path": "$.result.tools[*]._meta", "methods": ["tools/list"], "reason": "FastMCP-only tag metadata no client reads"}
  ],
  "kindMismatch": [
    {"kinds": ["unknown-tool"], "recorded": "tool-error", "port": "rpc-error", "reason": "the spec says -32602 for an unknown tool"}
  ],
  "notifications": [
    {"mode": "unordered", "notificationMethods": ["notifications/message"], "tools": ["crawl"], "reason": "workers log concurrently"}
  ],
  "skip": [
    {"labels": "^tools/call:fetch_live_price:", "reason": "calls a live exchange API; values change every second"}
  ],
  "enable": [
    {"normaliser": "list-order", "methods": ["resources/list"], "reason": "original lists a directory in readdir order"}
  ]
}
```

| Section | Reported as | Effect |
|---|---|---|
| `volatile` | `volatile:<name>` | `regex`: every match in every string becomes `<name>` on both sides. `path`: the value there becomes `<name>` on both sides where it exists (a value missing on one side still fails). |
| `ignore` | `ignore:<path>` | The key at `path` is removed from both sides. |
| `kindMismatch` | `error-kind` | Accepts the stated `recorded` → `port` outcome kinds (`result`, `tool-error`, `rpc-error`) for the listed rejection `kinds`; the bodies are then not compared. |
| `notifications` | `notifications:<mode>` | `unordered`: same events in any order. `presence`: at least one event per method on both sides. `ignore`: events dropped. `notificationMethods` limits which events. |
| `skip` | verdict `skipped` | The request is still sent (state stays in step) but not compared. Counted in `summary.skipped` and in STATUS. |
| `enable` | the normaliser's name | Opt-in normalisers: `list-order` (listing order ignored), `trailing-whitespace` (trailing spaces and final newlines in text blocks ignored). |

Paths are `$.result...`, `$.error...` or `$.events[...]...`, with `[n]`, `[*]`, `.*`, and `.$json`
to step into JSON held in a string (the string is then rewritten in canonical form). A `volatile`
regex that masks an unquoted number inside JSON text makes that text unparseable; use a `.$json`
path for those.

## Result format (`result.json`)

```json
{"summary": {"verdict": "pass", "pass": true, "requests": 38, "passed": 38, "failed": 0, "skipped": 0,
             "exact": 21, "normalisers": {"schema-cosmetic": 1, "validation-error-text": 15}},
 "requests": [{"seq": 5, "label": "tools/list", "method": "tools/list", "kind": "list", "verdict": "pass",
               "exact": false, "normalisers": [{"name": "schema-cosmetic", "detail": "...", "differencesRemoved": 6}],
               "diffs": []}],
 "session": "...", "server": {...}, "original": {...}, "rules": {...}, "stderr": "..."}
```

`exact` counts requests that matched before any normaliser ran. A failing request lists every
remaining difference as `{"path", "recorded", "port", "note"}`; `"<absent>"` marks a missing value.
`summary.pass` is true only when nothing failed and at least one request passed.

## Layout every port must follow

```
bindings/ports/<ecosystem>/<id>/
  <port source>      the ported server, same file names as the original where possible
  original.json      server entry that starts the ORIGINAL (usually under bindings/ports/upstream/)
  port.json          server entry that starts the PORT (use ${ENTRY_DIR})
  cases.json         hand-written valid cases ({} if auto-generation covers the server)
  rules.json         per-server rules ({} if none are needed)
  fixture/           files the server reads or writes; omit if it touches none
  session.jsonl      output of `record` against original.json
  result.json        output of `replay` against port.json
  PORT.md            what differed; must contain the first line printed by `replay.py loc`
```

```
R=bindings/ports/replay/replay.py; cd bindings/ports/<ecosystem>/<id>
python $R record --server-json original.json --out session.jsonl --fixture fixture --cases cases.json
python $R replay --server-json port.json --session session.jsonl --out result.json --fixture fixture --rules rules.json
python $R loc --original ../../upstream/<...>/server.py --port server.py     # paste into PORT.md
```

`PORT.md` must hold a line of the form `Lines changed: +<added> -<removed> (...)`, followed by what
was changed and why, and one line per `rules.json` entry saying what it excuses.

`report.py` walks every `<ecosystem>/<id>/` (all directories except `replay`, `upstream`,
`manifest`) and writes `STATUS.json` / `STATUS.md` with, per server: replay verdict, tools,
requests compared, matched, byte-for-byte matches, skipped, normalisers fired, per-server rule
counts, lines changed, and problems (missing files, a result older than its session, a session
that lacks a valid call or two invalid calls for some tool, `port.json` equal to `original.json`).
`--verify` re-runs every replay from `port.json` + `session.jsonl` instead of trusting `result.json`.

## `loc`

Blank lines are removed from both sides, then `diff -U0` counts added and removed lines (difflib if
`diff` is not installed). Directories are compared file by file by relative path; `node_modules`,
`.venv`, `__pycache__`, `.git`, `dist`, `build`, `target` and binary files are left out.

## Files

`replay.py` entry script, `cli.py`, `session.py` (record, replay), `transport.py` (stdio, HTTP),
`synth.py` (arguments from schemas), `compare.py` (diff, normalisers, rules), `schema.py`,
`loc.py`, `selftest.py`, `report.py`, `samples/` (a FastMCP and a TypeScript SDK original),
`tests/`.
