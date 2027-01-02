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
| `check-port DIR [--rerecord]` | The one command for a port directory: records the original twice if needed, replays the port, counts lines, writes `result.json` | 0 pass or pass-with-waivers, 1 fail |
| `record --server-json E --out S [--fixture D] [--cases C] [--once \| --runs N] [--timeout 30]` | Runs the ORIGINAL twice (fresh fixture each time; `--runs N` for more), writes the session `S`, marks what differs between the runs | 0, or 1 if the server went away or a request timed out in one run only |
| `replay --server-json E --session S --out R [--fixture D] [--rules J] [--timeout 30]` | Runs the PORT with the same requests, compares, writes `R` | 0 pass or pass-with-waivers, 1 any unexplained difference |
| `selftest [--keep DIR] [--http-port 8401]` | Proves the harness on the two sample servers | 0 only if every expectation holds |
| `loc --original A --port B [--json]` | Lines added / removed between two files or directories | 0 |
| `report.py [--verify \| --trust-results] [--root DIR] [--out DIR] [--bindings DIR]` | Re-runs every port's replay (`--verify`, the default), checks which build of the binding each port loaded, and writes `bindings/ports/STATUS.json` and `STATUS.md` | 0; 1 if a port ran on another build of the binding than the current one, or the build is older than its sources |

Exit code 2 means the harness could not run (bad entry, bad `rules.json`, bad `cases.json`).

Three verdicts: `pass` (only built-in rules were needed), `pass-with-waivers` (a hand-written
rule in `rules.json` was needed; each is listed with its reason), `fail`. Only `pass` counts in the
headline number of `STATUS.md`.

Tests: `cd bindings/ports/replay && python -m unittest` (standard library only; uses ports 8410 and 8411; about 3 minutes).
Selftest setup, once: `uv venv .venv && uv pip install -p .venv/bin/python fastmcp` here, and
`npm install` in `samples/node/` (both git-ignored).

## Server entry (`--server-json`)

```json
{"command": "python", "args": ["${ENTRY_DIR}/server.py"], "env": {"API_BASE": "http://127.0.0.1:8450"},
 "cwd": ".", "url": "http://127.0.0.1:8420/mcp", "readyTimeoutSec": 30, "timeoutSec": 30}
```

- `command` + `args` only: stdio. With `url`: streamable HTTP; if `command` is also given it is
  started first and the harness waits for the port to accept connections. `headers` adds HTTP headers.
- `source` (optional, used by `check-port`): the server's source file or directory, relative to
  the entry file, for the lines-changed count.
- `prepare` (optional): a command, as a list of strings, run from the entry's directory before
  EVERY start of the server (each recorded run, each replay, `report.py` included), with the
  server's environment. It is for what makes a generated port runnable from the tree as it is now;
  the five npm ports that hold a copy of `@tower-mcp/server` refresh the copy this way
  (`manifest/tools/sync_node_binding.mjs`), so no run can use an old one. A non-zero exit code
  stops the run (exit code 2); its output goes to the stderr log.
- Tokens replaced in every string of the entry and in request arguments, object keys included:
  `${FIXTURE}` (the fresh fixture copy), `${TMPDIR}` (a private temp directory), `${ENTRY_DIR}`
  (directory of the entry file).
- Each run copies `--fixture` into a new temp directory (empty if no fixture is given), exports its
  path as `REPLAY_FIXTURE`, sets `TMPDIR` next to it, and uses the copy as the working directory
  unless `cwd` is set (relative to the entry file). Both are deleted afterwards, so file effects
  are identical for the original and the port.
- Server stderr goes to `<out>.stderr.log`. Every process started is killed by process group.

### Credentials

Sessions are committed, and a server may echo what it can see (a `get-env` tool does). Two guards:

1. The server is started without the harness's credentials: every environment variable whose name
   contains `TOKEN`, `SECRET`, `ACCESS_KEY`, `PASSWORD`, `PASSWD`, `CREDENTIAL`, `API_KEY` or `APIKEY`,
   or starts with `AWS_`, `GH_`, `GITHUB_`, `CLOUDSDK_`, `GOOGLE_`, `AZURE_`, `ANTHROPIC_`, `CLAUDE_` or
   `OPENAI_` (any letter case), is withheld; `AWS_CA_BUNDLE` is kept. The entry's own `env` is added
   afterwards and is not filtered.
2. After recording, the session is searched for the value of every withheld variable (12 characters
   or longer, as written and as it reads JSON-escaped). If one is found, `record` writes nothing and
   exits 2, naming the variable and the request, never the value: the server got it some other way
   (a file, its own configuration). A value the server is handed anyway, inside a variable that is
   passed on or in the entry's `env`, is not searched for.

The second guard only knows the credentials in the harness's own environment. A secret the server
reads from a file that no variable repeats is not caught; keep such files out of the fixture.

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
   make up the two. Every call carries `_meta.progressToken`. A tool excluded in `cases.json` gets
   none of these calls.
6. One call of a tool that does not exist (`unknown-tool`).
7. Every listed resource read; every template read with the URIs in `$resources` or with each
   variable set to `replay`; one unknown URI (`unknown-resource`). If the server advertises
   `resources.subscribe`: `resources/subscribe` then `resources/unsubscribe` for every listed
   resource. If it advertises `completions`: one `completion/complete` (empty value) per template
   variable and per prompt argument.
8. Every prompt with required arguments only and with every argument (plus `$prompts` cases); one
   with the first required argument left out (`prompt-missing-arg`); one unknown prompt.
9. `ping`.

Then the whole run is repeated in a second fresh fixture (unless `--once`), and each answer of
run 1 is compared with run 2 by the same comparer and built-in rules that `replay` uses. A request
whose answers differ is marked `unstable` with the exact places that differ:

- JSON carried in a text block is entered, so one changing field does not excuse the rest.
  Replay compares that text character for character, so the marks are then tried on the two
  texts exactly as replay applies them. If the texts still differ, the keys came in another order
  or the text is spelled another way: a `jsonKeyOrder` mark is added (the text is compared with
  the members of every object in key order; each member, and the punctuation between members, is
  still compared as written), and if that does not make the two runs equal either, the text is
  marked as a plain string instead (next point). So whatever differs between the runs and is
  compared by replay ends up marked;
- for a string, the prefix and suffix both runs share are kept and only the middle may vary. The
  middle is widened to whole tokens (`[A-Za-z0-9_.:+-]`), so a clock whose leading digits happened
  to agree is excused as a whole;
- a number, boolean or null may take any value of the same JSON type;
- a key present in one run only may be present or absent.

The two runs are compared in the form replay compares in: fixture and temp paths as `${FIXTURE}` /
`${TMPDIR}`, the original's install directory as `${SERVER_DIR}` (see `server-install-path`). The
text a mark keeps around a changing value is written in that form too, and the header says so
(`"maskForm": "server-dir"`); the recorded answers themselves are kept as received.

If the two runs do not even issue the same requests (the listings changed), recording stops with
an error. Run 2's stderr is in `<out>.run2.stderr.log`.

`--runs N` records N runs instead of two (the default stays two; `check-port` records two). Every
further run is compared with run 1 in the same way and its differences are added to the marks: a
string keeps only the prefix and suffix that all runs share. Use it for a server whose answer
changes rarely (a cache that expires, a counter that rolls over), which two runs can miss. The
header then carries `"runs": N`, and run K's stderr is in `<out>.runK.stderr.log`.

### A request that never answers

A request that gets no answer within the timeout (`--timeout`, or `timeoutSec` in the entry) is
recorded with the response `{"timeout": <seconds>}` and the run goes on; `record` prints the count
and one `TIMEOUT` line per request, and the footer lists them. On replay the port must time out on
that request too: a port that answers fails it, and so does a port that times out where the
original answered. The events of a timed-out request are not compared (how many arrive before the
deadline is timing), and `summary.timeouts` counts the requests that timed out on both sides. Each
one costs the full timeout in every run, so prefer a short `timeoutSec` or an exclusion for a tool
that blocks by design. Two cases still stop or fail the recording: five requests in a row without
an answer (the server is hung, not slow on one call; exit 2), and a request that times out in one
run and is answered in another (listed as a failure; exit 1).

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

A case (and a `$sequence` entry) may carry `"_meta": {...}`: it is sent as the request's
`params._meta`, next to the progress token the harness adds (a `progressToken` of its own replaces
that one). The invalid calls derived from a case do not carry it.

`"auto": false` drops the auto-generated valid calls for that tool (it must then have at least one
case); the invalid calls are always sent and are derived from the first valid case. A tool name the
server does not list is an error.

**Nothing the harness sends may leave the machine.** Synthetic arguments are built for that: a
URL-typed argument (`format: uri` / `url` / `iri`, or a property named like `url`, `link`,
`callback_url`) gets `http://127.0.0.1:9/replay`, which is refused at once on the loopback
interface, and a `hostname` gets `localhost`. Hand-written cases follow the same rule: point a
fetch or browser tool at a file in `fixture/` (`file://${FIXTURE}/page.html`) or at a server the
entry itself starts on 127.0.0.1, never at a public site.

A tool that acts on the outside world whatever its arguments are (it POSTs feedback to a vendor,
sends mail, files a ticket) is excluded with a written reason:

```json
{"send_feedback": {"exclude": "POSTs every call, valid or not, to the vendor's feedback endpoint"}}
```

An excluded tool gets no automatic call at all, valid or invalid, and cannot appear in `$sequence`;
its definition in `tools/list` is still compared. `"exclude"` stands alone (no `cases`) and needs a
reason of at least a short sentence. The gap stays visible: the session header and `result.json`
list the tool with its reason (`excludedTools`), `replay` and `check-port` print an `EXCLUDED` line,
and `STATUS.md` reports it as a problem of that port.

## Session format (`session.jsonl`)

One JSON object per line.

```json
{"type": "header", "formatVersion": 1, "entry": {...}, "transport": "stdio", "fixture": true, "cases": true,
 "recordedTwice": true, "casesSha256": "...", "fixtureSha256": "...", "recordedAt": "...",
 "keyOrder": "as-sent", "serverDirs": ["/abs/dir/of/the/original"], "maskForm": "server-dir"}
{"type": "exchange", "seq": 1, "label": "initialize:2025-11-25", "kind": "protocol",
 "request": {"method": "initialize", "params": {...}}, "response": {"result": {...}}, "events": [], "elapsedMs": 12.3}
{"type": "notify", "seq": 2, "request": {"method": "notifications/initialized"}}
{"type": "exchange", "seq": 9, "label": "tools/call:add:valid:0", "kind": "valid", "note": "plain sum",
 "request": {"method": "tools/call", "params": {"name": "add", "arguments": {"a": 2, "b": 40}, "_meta": {"progressToken": "replay-9"}}},
 "response": {"result": {...}}, "events": [{"type": "notification", "method": "notifications/progress", "params": {...}}]}
{"type": "exchange", "seq": 31, "label": "tools/call:stamp:valid:0", "kind": "valid", "request": {...}, "response": {...}, "events": [],
 "unstable": [{"path": "$.result.content[0].text", "tokens": ["result", "content", 0, "text"], "prefix": "stamped at ", "suffix": " ok"}]}
{"type": "footer", "exchanges": 38, "byKind": {...}, "failures": [], "unstableRequests": 1}
```

- `response` is `{"result": ...}`, `{"error": ...}`, `{"timeout": 30.0}` (no answer within that many
  seconds; the run went on) or `{"failure": "server closed stdout (exit code 1)"}` (the server is gone).
- The header also carries `excludedTools` (`[{"tool", "reason"}]`) when `cases.json` excludes any and
  `runs` when it is not two; the footer carries `timeouts` (labels) when any request timed out.
- `events` are the notifications (`"type": "notification"`) and server requests (`"type": "request"`)
  received while that request was pending, in arrival order.
- `unstable` entries: `{"prefix", "suffix"}` (a string: only the middle may vary), `{"type": [...]}`
  (any value of these JSON types), `{"absent": true}` (the key may be missing), `{"jsonKeyOrder": true}`
  (JSON text whose keys may come in any order), `{"order": true}` (a listing changed order: recorded,
  never excused). Marks on a text are applied before the marks inside the JSON it holds.
- `kind` is one of `protocol`, `list`, `valid`, `invalid-missing`, `invalid-type`, `invalid-extra`,
  `invalid-shape`, `unknown-tool`, `unknown-resource`, `unknown-prompt`, `prompt-missing-arg`.
- The fields of a line are written in sorted order; everything inside them (request parameters,
  tool arguments, answers) keeps the order it was sent or received in, and the header says
  `"keyOrder": "as-sent"`. Replay sends the recorded parameters as they stand, so a server that echoes
  or depends on the order of its arguments gets the same bytes on both sides. A session without
  `keyOrder` was written with every object sorted: its arguments are replayed in alphabetical order,
  which is what the original saw only if the cases were written that way; record it again if a
  tool is sensitive to the order.
- Request parameters keep `${FIXTURE}` tokens; in responses the run's fixture and temp paths are
  written as `${FIXTURE}` / `${TMPDIR}`, in string values and in object keys (a result keyed by file
  path). Nothing else is rewritten.

## Equivalence rules

The compared value is `{"result" | "error": ..., "events": [...]}`. The default is structural
equality of all of it: same keys, same values, same array order. Numbers compare by value
(canonical JSON writes `1.0` as `1`); `true` is never `1`; `null` is never "absent". The four
listing arrays are matched by `name` / `uri` / `uriTemplate` so a missing entry is reported as
missing, and a different order is still a difference.

`_meta`, `structuredContent` (including FastMCP's `{"result": ...}` wrapping), `isError: true`,
content block order and types, resource and template `mimeType`, prompt roles, tool `description` /
`title` / `annotations` / `outputSchema`, the shape of logging notification `data`, error codes,
the outcome kind of every request (unknown tools included), and the text of every tool-authored
error are exact.

A difference is tolerated only by a named normaliser. A normaliser rewrites both sides into a
common form; it fires when that changes what differs. Every firing is written to the result
(`requests[].normalisers`, with a detail and, for per-server rules, the written reason) and counted
in `summary.normalisers`. What still differs after the last one is a failure. Built-in rules run
first; a hand-written rule is charged as a waiver only if the answer would not match without it.

### Outcome kinds

| Recorded \ Port | `result` | `tool-error` (`isError: true`) | `rpc-error` |
|---|---|---|---|
| `result` | compare | FAIL | FAIL |
| `tool-error` | FAIL | compare; text may differ only under `validation-error-text` | FAIL |
| `rpc-error` | FAIL (except `absent-capability`) | FAIL | compare; `code` must be equal; message may differ only under `validation-error-text` |

A cell marked FAIL can be turned into a pass only by a `kindMismatch` rule, and only for request
kinds the harness built to be rejected, never for a `valid` call.

A fourth outcome, `timeout`, matches only itself (see "A request that never answers"); no rule
turns a timeout on one side into a pass.

### Built-in normalisers

| Name | Applies to | Tolerates | Still required |
|---|---|---|---|
| `unstable-in-original` | requests marked `unstable` in the session | exactly the places where two runs of the original differed (see `record`) | everything else in that answer, including the text around a changing token |
| `default-isError-false` | results | `isError: false` on one side, absent on the other (the spec default) | `isError: true` on either side |
| `empty-prompt-arguments` | `prompts/list` | a prompt with `arguments: []` on one side and no `arguments` key on the other | a non-empty list on either side |
| `framework-fingerprint` | results and definitions | keys named `fastmcp` (or `_fastmcp...`) inside `_meta`; schema keys starting with `x-fastmcp-`; `execution: {"taskSupport": "forbidden"}` on a tool definition (the TypeScript SDK writes the default out); `capabilities.extensions["io.modelcontextprotocol/ui"]` when the original lists no `ui://` resource or template | every other `_meta` key, the schemas themselves, any other `execution` value, any other extension |
| `fixture-path` | everything, object keys included | this run's fixture / temp path where the recording says `${FIXTURE}` / `${TMPDIR}` | the rest of the string |
| `server-install-path` | everything, object keys included | the directory each server's own code is installed in, written as `${SERVER_DIR}` on both sides (below) | the rest of the string: file name below that directory, line number, message; every other path |
| `server-info` | `initialize` | extra `serverInfo` fields in the port; capabilities the port adds (a new key, or `false` becoming `true`) | `serverInfo.name`, `serverInfo.version`, `instructions`, `protocolVersion` equal; every recorded capability present in the port |
| `schema-cosmetic` | `inputSchema` / `outputSchema` in `tools/list` | schemas whose normal forms are identical (below) | types, required sets, enums, defaults, descriptions, constraints, hand-written titles, property sets |
| `validation-error-text` | requests of kind `invalid-*`, `unknown-*`, `prompt-missing-arg` | the wording of the rejection: the text blocks of an `isError` result, or `message` / `data` of a JSON-RPC error | same outcome kind; same error `code`; every other field; and for `invalid-*` calls both sides must reject for the same reason (below) |
| `absent-capability` | list methods whose capability the original did not advertise in `initialize` | original answers `-32601`, port answers an empty list | the port's list is empty and has no cursor; an original that advertises the capability is matched exactly |
| `opaque-cursor` | the four list methods | the value of `nextCursor` when both sides return one (replay continues with the port's cursor) | both have a cursor or neither; page contents |

`server-install-path` exists because the original and the port cannot be installed in the same place:
a stack trace or message that prints the server's own file (`File ".../site-packages/pkg/server.py",
line 12`) differs in that prefix. The directory comes from the entry: the directory `"source"` names
(the directory holding it when `"source"` is a file), else the directory of the first script
(`.py`, `.js`, `.mjs`, `.cjs`, `.ts`) among `command` and `args`; as written and with symbolic links
resolved. `record` keeps the original's in the session header (`serverDirs`). For a session recorded
before that, replay reads `original.json` next to the port's entry (its `source`, else its first
script); only if there is no such file does it fall back to the entry kept in the header, read as if
it stood in that directory (that entry is how the original was started and often has no `source`,
so on its own it names a directory only when the command line holds a script). Each side has only its
own directory replaced, so a port that prints the ORIGINAL's directory still differs, and only a
whole directory prefix counts (`.../pkg` in `.../pkg/server.py`, never in `.../pkg2/` or
`.../pkg-old/`). The parent directories, the interpreter and every dependency are compared as they are.

`fixture-path`, `server-install-path` and `unstable-in-original` compose: they run in that order, and
the marks of the third are written, and tested, in the form the first two leave (`maskForm` above).
A mark whose kept text holds the install directory (`File "<dir>/server.py", line 12, request <id>`)
therefore still fits both sides, each with its own directory. A session without `maskForm` has marks
cut out of the answer as it was received; replay rewrites them when it loads the session, cutting each
one again out of the recorded answer it describes, so the directory is replaced in the mark exactly
where it is replaced in the answer.

How JSON text is spelled (indentation, the space after `:` and `,`, `\uXXXX` escapes, key order
inside the text) is what a client reads, so it is compared: `text-json-whitespace` is opt-in (see
`enable` below) and a port that needs it is `pass-with-waivers`.

`validation-error-text` never applies to a `valid` call, so a message the server author wrote
(`raise ToolError("...")`, `throw new Error("...")`) must match character for character.

"Bad arguments" is not "no such tool". Each side's answer to an `invalid-*` call is compared with
that side's own answer to the `unknown-tool` call (tool name blanked). If one side answers the way
it answers an unknown tool and the other does not, the request fails, so a tool missing from the
port fails its invalid calls as well as its valid ones.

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
| `volatile` (waiver) | `volatile:<name>` | `regex`: every match in every string becomes `<name>` on both sides. `path`: the value there becomes `<name>` on both sides where it exists (a value missing on one side still fails). |
| `ignore` (waiver) | `ignore:<path>` | The key at `path` is removed from both sides. |
| `kindMismatch` (waiver) | `error-kind` | Accepts the stated `recorded` → `port` outcome kinds (`result`, `tool-error`, `rpc-error`) for the listed rejection `kinds`; the bodies are then not compared. |
| `notifications` (waiver) | `notifications:<mode>` | `unordered`: same events in any order. `presence`: at least one event per method on both sides. `ignore`: events dropped. `notificationMethods` limits which events. |
| `skip` (waiver) | verdict `skipped` | Allowed only for requests marked `unstable` in the session; a skip that covers a request the original answers identically twice, or that matches nothing, makes the rules file invalid (exit 2). The request is still sent (state stays in step) but not compared. |
| `enable` (waiver) | the normaliser's name | Opt-in normalisers: `list-order` (listing order ignored), `trailing-whitespace` (trailing spaces and final newlines in text blocks ignored), `text-json-whitespace` (two text blocks or resource texts that both parse as a JSON object or array with equal values match however they are spelled; plain text and JSON scalars stay exact). |

Whenever one of these is needed for a request to match, the port is `pass-with-waivers`, and the
rule, its reason and the requests it was used on are listed in `summary.waivers` and in
`STATUS.md`. A rule that is present but not needed (the built-in rules, including
`unstable-in-original`, already cover the difference) costs nothing. Most `volatile` rules are
unnecessary now: record twice and the evidence excuses the changing value.

Paths are `$.result...`, `$.error...` or `$.events[...]...`, with `[n]`, `[*]`, `.*`, and `.$json`
to step into JSON held in a string (the rest of the string keeps its spelling, so indentation, separators, key order and escapes are still compared; only a rule that removes a member makes the string be rewritten in canonical form). A `volatile`
regex that masks an unquoted number inside JSON text makes that text unparseable; use a `.$json`
path for those.

## Result format (`result.json`)

```json
{"summary": {"verdict": "pass-with-waivers", "pass": true, "requests": 38, "passed": 38, "failed": 0, "skipped": 0,
             "exact": 21, "normalisers": {"schema-cosmetic": 1, "validation-error-text": 15, "ignore:$.result._meta": 2},
             "waivers": [{"rule": "ignore:$.result._meta", "reason": "...", "requests": ["tools/call:a:valid:0", "..."]}]},
 "requests": [{"seq": 5, "label": "tools/list", "method": "tools/list", "kind": "list", "verdict": "pass",
               "exact": false, "normalisers": [{"name": "schema-cosmetic", "detail": "...", "differencesRemoved": 6}],
               "diffs": []}],
 "session": "...", "recordedTwice": true, "server": {...}, "original": {...}, "rules": {...}, "stderr": "...",
 "binding": {"loaded": [{"kind": "node", "path": ".../tower-mcp.linux-x64-gnu.node", "nativeSha256": "...",
                         "packageSha256": "...", "packageFiles": 16}]},
 "loc": {"added": 3, "removed": 4, "total": 7, "originalLines": 68, "portLines": 67, "files": [...]}}
```

`summary.timeouts` counts requests that timed out in the recording and in the port alike (each has
`"timeout": true`); `summary.excludedTools` counts, and the top-level `excludedTools` lists, the tools
`cases.json` excludes. `exact` counts requests that matched before any normaliser ran. A failing request lists every
remaining difference as `{"path", "recorded", "port", "note"}`; `"<absent>"` marks a missing value.
`binding` is what the server had loaded of the tower-mcp binding when the session ended (see "Which
build a port ran on").
`summary.pass` is true when nothing failed and at least one request passed; `summary.verdict` is
`pass`, `pass-with-waivers` or `fail`. A request marked unstable carries `unstableInOriginal` (the
paths). `loc` is written by `check-port`.

## Layout every port must follow

```
bindings/ports/<ecosystem>/<id>/
  <port source>      the ported server, same file names as the original where possible
  original.json      server entry that starts the ORIGINAL (usually under bindings/ports/upstream/);
                     "source": path of its source file or directory
  port.json          server entry that starts the PORT (use ${ENTRY_DIR}); "source": the port's source
  cases.json         hand-written valid cases ({} if auto-generation covers the server)
  rules.json         per-server rules ({} if none are needed; every entry may cost a waiver)
  fixture/           files the server reads or writes; omit if it touches none
  session.jsonl      written by check-port (the original, recorded twice)
  result.json        written by check-port
  PORT.md            what was changed and why; one line per rules.json entry saying what it excuses
```

One command does the work:

```
python bindings/ports/replay/replay.py check-port bindings/ports/<ecosystem>/<id>
```

It records the original twice when `session.jsonl` is missing or no longer matches
`original.json`, `cases.json` or `fixture/` (or with `--rerecord`), replays `port.json` with
`rules.json`, writes `result.json` including the lines-changed count, refreshes a
`Lines changed: ...` line in `PORT.md` if the file has one, and prints every failing request.

`report.py` is what produces `STATUS.json` / `STATUS.md`. It walks every `<ecosystem>/<id>/` (all
directories except `replay`, `upstream`, `manifest`) and re-runs each replay from `port.json` +
`session.jsonl`, so a stale or hand-edited `result.json` cannot count (`--trust-results` reads the
files instead and marks the output as not verified). Per server it reports: verdict (`pass`,
`pass-with-waivers`, `fail`, or `missing`), tools, requests compared, matched, byte-for-byte
matches, skipped, normalisers fired, per-server rule counts, lines changed, and problems (missing
files, a session recorded once, a session that lacks a valid call or two invalid calls for some
tool, `port.json` equal to `original.json`, a `result.json` that disagrees with the fresh replay).
The headline counts `pass` only; ports that pass with waivers are counted separately and each
waiver is listed with its reason.

### Which build a port ran on

A port's pass is evidence about the binding it loaded, which need not be the one in the tree: a
generated port tree may hold a copy of the npm package, and every upstream venv holds an installed
wheel. So before `replay` stops a server it reads `/proc/<pid>/maps` of the server's processes (the
server's whole session, so a wrapper's children count), finds the native module of the binding
(`tower-mcp.<platform>.node`, or `tower_mcp/_native.*`), and writes into the result its path, its
sha256 (`nativeSha256`) and a sha256 over the package files next to it (`packageSha256`: for Node the
files `package.json` publishes, for Python every file of the `tower_mcp` package except the native
module and byte-code). `check-port` prints it as a `BINDING` line.

`report.py` compares that with the current build: `bindings/node` as it is, and the newest wheel in
`bindings/target/wheels`. A port of `npm` must have loaded exactly one Node build and a port of `pypi`
exactly one Python build, equal to the current one in both hashes; otherwise the port is reported
as FAIL with a `STALE BINDING` problem (its replay verdict is kept as `replayVerdict`), and
`report.py` exits 1. It also exits 1 when the build itself is behind: the wheel does not hold the
Python sources as they are, or the addon or wheel is older than the Rust sources (`bindings/core`,
the binding's own `src`, `crates/`). The `Binding` section of `STATUS.md` lists the hashes. With
`--trust-results` the same check is made on what each `result.json` recorded. Where there is no
`/proc` (macOS, Windows) the build cannot be identified; that is reported as a problem of the port
and does not fail it.

## Known limits

- **Events are attributed by timing.** A notification or server request belongs to the request
  that was pending when it arrived, plus a 30 ms settle window after the answer. JSON-RPC does not
  say which request caused a notification (only progress carries a token), so a server that emits
  one late, from a background task, or between two requests can have it recorded under the next
  request or not at all, and the same server can differ from itself between runs. Two recorded runs
  mark such a request `unstable`; a `notifications` rule (`unordered`, `presence`, `ignore`) is the
  explicit waiver. Over streamable HTTP only the POST responses are read: what a server sends on a
  standalone GET stream is not seen.
- **The credential search is by value** (see "Credentials"): it finds the harness's own withheld
  variables, not secrets the server has from elsewhere.
- **A timed-out request says nothing about what the server did.** Both sides not answering within
  the deadline is all that is compared.
- **Excluded tools are not exercised at all**; only their definitions are compared.

## `loc`

Blank lines are removed from both sides, then `diff -U0` counts added and removed lines (difflib if
`diff` is not installed). Directories are compared file by file by relative path; `node_modules`,
`.venv`, `__pycache__`, `.git`, `dist`, `build`, `target` and binary files are left out.

## Files

`replay.py` entry script, `cli.py`, `session.py` (record, replay), `transport.py` (stdio, HTTP),
`synth.py` (arguments from schemas), `compare.py` (diff, normalisers, rules), `schema.py`,
`loc.py`, `checkport.py`, `binding.py` (which build a server loaded), `selftest.py`, `report.py`, `samples/` (a FastMCP and a TypeScript SDK original),
`tests/`.
