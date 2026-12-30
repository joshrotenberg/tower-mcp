# Port replay status

Generated 2026-12-30T04:50:54+00:00 by `bindings/ports/replay/report.py` (every replay re-run).

**39 of 40 ports pass their recorded replay with no waiver.** 0 more pass only with hand-written waivers, 1 fail, 0 have no result. 39 pass with every required file present.

**A pass is not identical bytes.** Of 3658 requests, 3652 matched; 2918 (80%) were answered byte-for-byte as recorded, and 734 matched only after a named normaliser rewrote both sides. "Byte-for-byte" means the answer and its notifications are the same JSON values as the recording before any normaliser runs (object key order and the spelling of a number aside; every string, the text of every content block included, character for character). The normalisers and what each one forgives are in `replay/README.md`.

| Ecosystem | Ports | Pass | With waivers | Fail | Requests | Matched | Byte-for-byte | Matched only normalised |
|---|---|---|---|---|---|---|---|---|
| npm | 20 | 20 | 0 | 0 | 1274 | 1274 | 997 (78%) | 277 |
| pypi | 20 | 19 | 0 | 1 | 2384 | 2378 | 1921 (81%) | 457 |

## Per port

| Ecosystem | Server | Replay | Matched / total | Byte-for-byte | Normalisers fired (requests) | Per-server rules | Tools | Skipped | Lines changed | Problems |
|---|---|---|---|---|---|---|---|---|---|---|
| npm | js-bytebase-dbhub | PASS | 34 / 34 | 34 (100%) | none | none | 2 | 0 | +5 -5 |  |
| npm | js-chrome-devtools-mcp | PASS | 166 / 166 | 129 (78%) | fixture-path x36, unstable-in-original x3, validation-error-text x1 | none | 38 | 0 | +2 -2 |  |
| npm | js-drawio-mcp | PASS | 68 / 68 | 55 (81%) | fixture-path x11, server-info x1, unstable-in-original x1 | none | 9 | 0 | +3 -3 |  |
| npm | js-eslint-mcp | PASS | 17 / 17 | 13 (76%) | fixture-path x4 | none | 1 | 0 | +2 -2 |  |
| npm | js-letoribo-mcp-graphql-enhanced | PASS | 43 / 43 | 41 (95%) | server-info x1, unstable-in-original x1 | none | 3 | 0 | +2 -2 |  |
| npm | js-modelcontextprotocol-server-everything | PASS | 150 / 150 | 129 (86%) | fixture-path x4, unstable-in-original x9, validation-error-text x8 | none | 20 | 0 | +25 -25 |  |
| npm | js-modelcontextprotocol-server-filesystem | PASS | 109 / 109 | 57 (52%) | fixture-path x48, server-info x1, unstable-in-original x3, validation-error-text x1 | none | 18 | 0 | +6 -6 |  |
| npm | js-modelcontextprotocol-server-memory | PASS | 60 / 60 | 60 (100%) | none | none | 9 | 0 | +4 -4 |  |
| npm | js-modelcontextprotocol-server-pdf | PASS | 57 / 57 | 43 (75%) | fixture-path x10, server-info x1, unstable-in-original x4, validation-error-text x1 | none | 9 | 0 | +5 -5 |  |
| npm | js-modelcontextprotocol-server-postgres | PASS | 23 / 23 | 22 (96%) | server-info x1 | none | 1 | 0 | +4 -3 |  |
| npm | js-modelcontextprotocol-server-sequential-thinking | PASS | 21 / 21 | 21 (100%) | none | none | 1 | 0 | +4 -4 |  |
| npm | js-next-devtools-mcp | PASS | 35 / 35 | 32 (91%) | fixture-path x2, server-info x1 | none | 4 | 0 | +4 -4 |  |
| npm | js-pandacss-mcp | PASS | 61 / 61 | 47 (77%) | fixture-path x7, validation-error-text x7 | none | 12 | 0 | +2 -2 |  |
| npm | js-playwright-mcp | PASS | 136 / 136 | 91 (67%) | fixture-path x43, unstable-in-original x26, validation-error-text x2 | none | 25 | 0 | +7 -6 |  |
| npm | js-qwen-code-node-repl-mcp | PASS | 29 / 29 | 27 (93%) | fixture-path x1, unstable-in-original x1, validation-error-text x1 | none | 2 | 0 | +2 -2 |  |
| npm | js-react-grab-mcp | PASS | 15 / 15 | 14 (93%) | validation-error-text x1 | none | 1 | 0 | +5 -4 |  |
| npm | js-shopify-dev-mcp | PASS | 43 / 43 | 39 (91%) | fixture-path x2, unstable-in-original x3 | none | 5 | 0 | +3 -2 |  |
| npm | js-tlaplus-mcp | PASS | 32 / 32 | 24 (75%) | fixture-path x7, server-info x1, unstable-in-original x7 | none | 3 | 0 | +3 -3 |  |
| npm | js-ui5-mcp-server | PASS | 53 / 53 | 39 (74%) | fixture-path x11, validation-error-text x3 | none | 10 | 0 | +6 -6 |  |
| npm | js-wonderwhy-er-desktop-commander | PASS | 122 / 122 | 80 (66%) | fixture-path x22, unstable-in-original x18, validation-error-text x5 | none | 25 | 0 | +3 -3 |  |
| pypi | py-awslabs-aws-documentation-mcp-server | PASS | 43 / 43 | 41 (95%) | schema-cosmetic x1, server-info x1 | none | 5 | 0 | +4 -4 |  |
| pypi | py-awslabs-aws-iac-mcp-server | PASS | 60 / 60 | 34 (57%) | framework-fingerprint x26, server-info x1, unstable-in-original x2 | none | 9 | 0 | +8 -8 |  |
| pypi | py-basic-memory | PASS | 226 / 226 | 157 (69%) | fixture-path x6, framework-fingerprint x61, server-info x1, unstable-in-original x24, validation-error-text x1 | none | 16 | 0 | +81 -75 |  |
| pypi | py-chroma-mcp | PASS | 80 / 80 | 73 (91%) | schema-cosmetic x1, server-info x1, unstable-in-original x2, validation-error-text x3 | none | 13 | 0 | +1 -1 |  |
| pypi | py-code-review-graph | PASS | 153 / 153 | 111 (73%) | empty-prompt-arguments x1, fixture-path x35, framework-fingerprint x3, server-info x1, unstable-in-original x5 | none | 30 | 0 | +9 -6 |  |
| pypi | py-dbt-mcp | PASS | 77 / 77 | 65 (84%) | schema-cosmetic x1, server-info x1, unstable-in-original x10 | none | 13 | 0 | +22 -22 |  |
| pypi | py-duckduckgo-mcp-server | PASS | 43 / 43 | 41 (95%) | schema-cosmetic x1, server-info x1 | none | 3 | 0 | +17 -68 |  |
| pypi | py-excel-mcp-server | PASS | 315 / 315 | 227 (72%) | fixture-path x87, server-info x1, unstable-in-original x1 | none | 46 | 0 | +8 -7 |  |
| pypi | py-jupyter-mcp-server | PASS | 111 / 111 | 98 (88%) | schema-cosmetic x1, server-info x1, unstable-in-original x11 | none | 19 | 0 | +27 -27 |  |
| pypi | py-markitdown-mcp | PASS | 25 / 25 | 24 (96%) | server-info x1 | none | 1 | 0 | +5 -29 |  |
| pypi | py-mcp-brasil | PASS | 299 / 299 | 270 (90%) | empty-prompt-arguments x1, framework-fingerprint x29, server-info x1 | none | 7 | 0 | +159 -152 |  |
| pypi | py-mcp-clickhouse | PASS | 44 / 44 | 28 (64%) | empty-prompt-arguments x1, framework-fingerprint x16, server-info x1 | none | 4 | 0 | +12 -13 |  |
| pypi | py-mcp-server-calculator | PASS | 20 / 20 | 18 (90%) | schema-cosmetic x1, server-info x1 | none | 1 | 0 | +1 -1 |  |
| pypi | py-mcp-server-fetch | PASS | 32 / 32 | 29 (91%) | schema-cosmetic x1, server-info x1, validation-error-text x1 | none | 1 | 0 | +10 -26 |  |
| pypi | py-mcp-server-git | PASS | 134 / 134 | 104 (78%) | fixture-path x29, schema-cosmetic x1, server-info x1 | none | 15 | 0 | +9 -25 |  |
| pypi | py-mcp-server-time | PASS | 39 / 39 | 37 (95%) | schema-cosmetic x1, server-info x1 | none | 3 | 0 | +9 -25 |  |
| pypi | py-office-powerpoint-mcp-server | PASS | 221 / 221 | 183 (83%) | fixture-path x19, schema-cosmetic x1, server-info x1, validation-error-text x17 | none | 37 | 0 | +16 -16 |  |
| pypi | py-office-word-mcp-server | PASS | 336 / 336 | 271 (81%) | fixture-path x36, framework-fingerprint x2, server-info x1, unstable-in-original x1, validation-error-text x26 | none | 54 | 0 | +2 -2 |  |
| pypi | py-postgres-mcp | FAIL | 75 / 81 | 73 (90%) | schema-cosmetic x1, server-info x1, unstable-in-original x5 | none | 9 | 0 | +6 -6 |  |
| pypi | py-serena-agent | PASS | 45 / 45 | 37 (82%) | fixture-path x6, schema-cosmetic x1, server-info x1, unstable-in-original x2 | none | 3 | 0 | +10 -10 |  |

## Normalisers

Requests on which each rule changed what differed (a request can need more than one).

| Normaliser | npm | pypi | All |
|---|---|---|---|
| `empty-prompt-arguments` | 0 | 3 | 3 |
| `fixture-path` | 208 | 218 | 426 |
| `framework-fingerprint` | 0 | 137 | 137 |
| `schema-cosmetic` | 0 | 12 | 12 |
| `server-info` | 7 | 20 | 27 |
| `unstable-in-original` | 76 | 63 | 139 |
| `validation-error-text` | 30 | 48 | 78 |

<!-- report.py writes everything above this line; what follows is kept as it is -->

## What "lines changed" does not count

Added by hand (fidelity pass, 2026-12-30). `Lines changed` is the diff between the original server's
source and the port's. A small number there is possible only because of code that the number leaves out:

| What | Where | Lines (`wc -l`, 2026-12-30) |
|---|---|---|
| The Python layer that stands in for FastMCP 3.x / 4.x and the mcp SDK 1.x / 2.x | `bindings/python/python` (66 `.py` files) | 7,242 |
| The JavaScript layer that stands in for `@modelcontextprotocol/sdk` | `bindings/node/*.js` and `bindings/node/sdk*` (12 files) | 3,819 |
| The host both sit on (spec, compatibility layer) | `bindings/core/src` | 4,855 |
| The two native modules | `bindings/python/src`, `bindings/node/src` | 952 + 693 |

(The Node and core counts are of a tree another change was being made in when they were taken.)

Nor does it count environment. Until this pass nine Python entries (`port.json`) set a variable that told
the binding which framework release to imitate: `TOWER_MCP_SERVER_VERSION` in py-awslabs-aws-iac-mcp-server
(3.4.18), py-basic-memory (4.2.6), py-chroma-mcp (1.6.0), py-dbt-mcp, py-mcp-server-calculator,
py-office-powerpoint-mcp-server, py-postgres-mcp (1.30.0 each) and py-office-word-mcp-server (4.2.12), and
`TOWER_MCP_SDK_VERSION=2.2.0` in py-serena-agent. All nine are gone: the binding now reads the version of
the `fastmcp` / `mcp` package installed next to the server from the name of its `.dist-info` directory
(nothing is imported), reports it as `serverInfo.version` where the original gave none, and keeps that
release's conventions. That works here because every port runs in its original's virtualenv, where the
framework is still installed. A user who uninstalls the framework writes instead:

- for the eight `TOWER_MCP_SERVER_VERSION` ports, `version="<what the original reported>"` in the
  constructor (`FastMCP("name", version="4.2.12")`): one changed line in the port, which `Lines changed`
  would count, or the environment variable, which it would not. py-chroma-mcp needs the mcp release
  either way: the binding takes from "1.6.0" that this is mcp before 1.10;
- for py-serena-agent, `TOWER_MCP_SDK_VERSION=2.2.0` (there is no constructor argument for the SDK release).

## What "byte-for-byte" and "pass" mean after the fidelity pass

Added by hand (2026-12-30). The tables above this line are `report.py`'s; for the 20 pypi ports they are
from three `check-port` runs on one wheel (sha256 `e57321fd49e4...e64975`), no recording made again.

- `text-json-whitespace` is now opt-in and no port enables it: every JSON text a pypi port returns is
  spelled as its original spells it (indentation, separators, escapes, key order, floats). A value masked
  inside JSON text (`unstable-in-original`, `volatile`) no longer rewrites the rest of that text.
- `server-install-path` is a new built-in; it has not fired on any port yet.
- pypi, 2,384 requests, all matched: byte-for-byte 856 before, 1,122 after. `validation-error-text` fired
  425 times before, 159 after; `text-json-whitespace` 156 before, 0 after (and off); the other rules are
  unchanged (`default-isError-false` 944, `fixture-path` 218, `framework-fingerprint` 137,
  `unstable-in-original` 63, `server-info` 20, `schema-cosmetic` 12, `empty-prompt-arguments` 3).
- The ceiling is not 2,384. Each ORIGINAL replayed against its own recording answers 2,066 requests
  byte-for-byte: `fixture-path` (218), `unstable-in-original` (63) and `validation-error-text` (47) fire
  for the original itself. The 47 are an artefact of 13 recordings made before the harness kept argument
  order (`keyOrder` absent in the session header): pydantic prints the arguments it was given, the
  recording has them in the order first sent and the replay sends them sorted.
- What still differs, and where it would have to change:
  - `"isError": false` (944): every original sends it on every successful call; the engine's result type
    leaves a false `isError` out, so the Python layer cannot send it. 689 of the 944 requests differ in
    nothing else. Needs a change in `bindings/core`.
  - Refusals the engine words itself, before any Python runs (112 of the 159): `prompts/get` with a
    required argument missing (59), unknown prompt (20), unknown resource (20), and `tools/call` whose
    `arguments` is not an object (13, where the originals add `"data": ""`). Needs `bindings/core`.
  - The 47 above (recordings).
  - `server-info` (20), `framework-fingerprint` (137), `schema-cosmetic` (12), `empty-prompt-arguments` (3):
    listings and `initialize`, not looked at in this pass.
- py-postgres-mcp passed two of the three runs. In the second, `analyze_db_health` reported 9 connections
  where the recording has 8, while js-modelcontextprotocol-server-postgres was being recorded against the
  same PostgreSQL (the two must not run together). It passed three further runs alone.
- Not re-run here: the 20 npm ports. Their rows are their own `result.json`. Nine of their requests have
  an unstable value inside JSON text (js-tlaplus-mcp 7, js-drawio-mcp 1, js-letoribo-mcp-graphql-enhanced 1)
  and so are compared more strictly by the harness than when those results were written.

## Integration rerun: three runs of every port from one build

This section was added by hand after an earlier rerun (commit `7d0e375`), before the fidelity pass
described above: its counts are of that build and of the harness as it was then (`text-json-whitespace`
still built in).

- Commit `7d0e375` (`fix(bindings): Python 3.10 to 3.12 support in the SDK shim; test it in CI`).
- Python wheel `tower_mcp-0.1.0-cp310-abi3-manylinux_2_38_x86_64.whl`, sha256 `28da9622c446...4ededc`
  (native module `40624f2d8a08...`), force-reinstalled into all 20 upstream venvs (all Python 3.13). Before
  the reinstall the venvs held four different builds of the wheel.
- Node addon `tower-mcp.linux-x64-gnu.node`, sha256 `9abbdf6d2867...60d3c112`.
- Every generated port tree (`upstream/_work/*-port`, 29 of them) deleted and rebuilt with the port's
  `apply.sh`; `setup.sh` rerun for the six ports that link `node_modules` in place.
- Each port: `replay.py check-port <dir>` three times in a row, no `--rerecord`, at most three different
  servers at once. `pass` means 3 of 3, `flaky` 1 or 2 of 3, `fail` 0 of 3.

**Result: pypi 20 pass, 0 flaky, 0 fail; npm 20 pass, 0 flaky, 0 fail** (3,657 requests per run, all
matched; no waivers, every `rules.json` is empty), **after three recordings were made again** (below).
With the recordings as committed, 37 passed and 3 failed 0 of 3.

### Recordings made again (`check-port --rerecord`)

In each case the ORIGINAL, replayed against its own committed recording, failed the same request as the
port, so the recording was stale and the port was not at fault. No shared binding code was changed.

| Server | Before | Request that differed (original and port alike) | Cause |
|---|---|---|---|
| py-mcp-server-time | 38/39, 0 of 3 | `get_time_ago:valid:0`: recorded `Saturday`, answered `Sunday` | The clock is not frozen. The case goes back 3 d 2 h 1 min 30 s in Europe/Paris; recorded 00:31 UTC, replayed 01:53 UTC, which is past the moment (01:01:30 UTC) where the answer's day changes. The new recording holds until 23:00 UTC of 2026-12-30. |
| py-postgres-mcp | 80/81, 0 of 3 | `get_object_details:valid:0`: constraint names `16397_16415_N_not_null` became `16452_16471_N_not_null` | PostgreSQL's generated names carry OIDs. This rerun ran `pg_setup.sh`, as a fresh checkout must, and that rebuilds the database. |
| py-awslabs-aws-documentation-mcp-server | 42/43, 41/43, 42/43, 0 of 3 | `search_documentation:valid:0` and `:valid:1`: other relationships, other order | Live answers of the AWS documentation search, 100 minutes after the recording. The three runs did not even fail the same way. |

Since this rerun the three have been made reproducible and recorded once more (each then passed
three runs, and a fourth by the orchestrator): `py-mcp-server-time` runs original and port under a
frozen clock, `py-postgres-mcp`'s fixture declares its rules as named constraints (the test database
was rebuilt before every run), and `py-awslabs-aws-documentation-mcp-server` runs original and port
against recorded responses of the remote service instead of the live one. Each PORT.md says what
that costs.

### One row per server

"Tools ok/total" counts tools with at least one call of kind `valid` that the original answered with a
result that is not `isError` (counted from `session.jsonl`). A tool can answer its own error text without
`isError`; the caveat column, taken from each `PORT.md`, says where that matters.

| Server | Eco | Upstream package | Framework | Verdict | Runs | Matched | Lines +/- | Original lines | Tools ok/total | Caveat |
|---|---|---|---|---|---|---|---|---|---|---|
| py-awslabs-aws-documentation-mcp-server | pypi | awslabs.aws-documentation-mcp-server 1.2.8 | mcp 2.4.1 | pass | 3/3 | 43/43 | +4 -4 | 2416 | 5/5 | every valid call is a LIVE network call (docs.aws.amazon.com); recording goes stale as search results drift: re-recorded in this run |
| py-awslabs-aws-iac-mcp-server | pypi | awslabs.aws-iac-mcp-server 1.0.27 | fastmcp 3.4.18 | pass | 3/3 | 60/60 | +8 -8 | 6253 | 9/9 | Knowledge server answers come from a local cassette; troubleshoot_cloudformation_deployment by its failure path only (needs AWS credentials) |
| py-basic-memory | pypi | basic-memory 1.1.0 | fastmcp 4.2.6 | pass | 3/3 | 226/226 | +81 -75 | 133791 | 16/16 | stdio only; LD_PRELOAD moving fake clock; CPU-load-sensitive upstream race; embedding model fetched once from Hugging Face; AGPL, patch only |
| py-chroma-mcp | pypi | chroma-mcp 0.2.6 | mcp 1.6.0 | pass | 3/3 | 80/80 | +1 -1 | 590 | 12/13 | stdio only, ephemeral client; chroma_fork_collection error path only; initialize answers 2024-11-05 by rewriting the answer |
| py-code-review-graph | pypi | code-review-graph 2.4.0.1 | fastmcp 4.2.12 | pass | 3/3 | 153/153 | +9 -6 | 86657 | 30/30 | stdio only; LD_PRELOAD frozen clock; embedding tools answer "not available"; HTTP guard differs from upstream |
| py-dbt-mcp | pypi | dbt-mcp 2.10.4 | mcp 1.30.0 | pass | 3/3 | 77/77 | +22 -22 | 16607 | 13/13 | loads the mcp SDK for its client role (server classes imported, not instantiated); 3 requests need the live network (docs.getdbt.com, CDN); platform toolsets off |
| py-duckduckgo-mcp-server | pypi | duckduckgo-mcp-server 0.8.0 | mcp 2.4.1 | pass | 3/3 | 43/43 | +17 -68 | 3814 | 3/3 | search and expand_link by failure/unknown-token path only (live search not reachable by design); SSE, CORS, /health not ported |
| py-excel-mcp-server | pypi | excel-mcp-server 2.6.4 | mcp 2.4.1 | pass | 3/3 | 315/315 | +8 -7 | 34601 | 45/46 | stdio only; read_vba error path only; list_workbooks only on an empty directory |
| py-jupyter-mcp-server | pypi | jupyter-mcp-server 2.3.10 | mcp 2.4.1 | pass | 3/3 | 111/111 | +27 -27 | 18971 | 18/19 | loads the mcp SDK through a dependency (reactor_mcp_server), not as the server; tasks extension advertised but not served; HTTP mode not ported; connect_to_jupyter refusal only |
| py-markitdown-mcp | pypi | markitdown-mcp 0.0.1a9 | mcp 2.4.1 | pass | 3/3 | 25/25 | +5 -29 | 130 | 1/1 | stdio only in the replay; https: not covered |
| py-mcp-brasil | pypi | mcp-brasil 0.16.0 | fastmcp 4.2.12 | pass | 3/3 | 299/299 | +159 -152 | 52233 | 7/7 | stdio only; LD_PRELOAD frozen clock; data tools by network-failure path only; planejar_consulta by its "no key" answer; custom routes not served |
| py-mcp-clickhouse | pypi | mcp-clickhouse 0.10.0 | fastmcp 4.2.12 | pass | 3/3 | 44/44 | +12 -13 | 3765 | 1/4 | list_databases, list_tables, run_query by connection-failure path only (no ClickHouse server); only chDB runs for real |
| py-mcp-server-calculator | pypi | mcp-server-calculator 0.3.0 | mcp 1.30.0 | pass | 3/3 | 20/20 | +1 -1 | 63 | 1/1 | stdio only |
| py-mcp-server-fetch | pypi | mcp-server-fetch 2026.12.25 | mcp 2.4.1 | pass | 3/3 | 32/32 | +10 -26 | 3153 | 1/1 | only a local fixture site is fetched; stdio only in the replay |
| py-mcp-server-git | pypi | mcp-server-git 2026.12.25 | mcp 2.4.1 | pass | 3/3 | 134/134 | +9 -25 | 1979 | 15/15 | stdio only in the replay; repository built per run with fixed dates |
| py-mcp-server-time | pypi | mcp-server-time 2026.12.25 | mcp 2.4.1 | pass | 3/3 | 39/39 | +9 -25 | 579 | 3/3 | clock not frozen: recording holds only for part of the day it was made (day_of_week, a 3d 2h offset in Europe/Paris): re-recorded in this run |
| py-office-powerpoint-mcp-server | pypi | office-powerpoint-mcp-server 2.0.7 | mcp 1.30.0 | pass | 3/3 | 221/221 | +16 -16 | 8901 | 37/37 | stdio only; add_connector returns the server's own error text on both sides (upstream fault) |
| py-office-word-mcp-server | pypi | office-word-mcp-server 1.1.11 | fastmcp 4.2.12 | pass | 3/3 | 336/336 | +2 -2 | 5939 | 54/54 | stdio only; several tools answer upstream's own error texts; convert_to_pdf needs LibreOffice |
| py-postgres-mcp | pypi | postgres-mcp 0.4.0 | mcp 1.30.0 | pass | 3/3 | 81/81 | +6 -6 | 6633 | 9/9 | needs the PostgreSQL fixture on 8301; index/workload tools by "extension not installed" answer only; recording embeds table OIDs, so pg_setup.sh makes it stale: re-recorded in this run |
| py-serena-agent | pypi | serena-agent 2.1.0 | mcp 2.2.0 | pass | 3/3 | 45/45 | +10 -10 | 26552 | 3/3 | stdio only; 3 tools, the rest through serena_repl; version line with the repository HEAD left out of the cases; GPL, patch only |
| js-bytebase-dbhub | npm | @bytebase/dbhub 2.9.0 | @modelcontextprotocol/server 2.6.0 | pass | 3/3 | 34/34 | +5 -5 | 34256 | 2/2 | stdio only (HTTP mode not ported); SQLite only |
| js-chrome-devtools-mcp | npm | chrome-devtools-mcp 1.17.0 | bundled into the package build (no separate SDK install) | pass | 3/3 | 166/166 | +2 -2 | 89601 | 38/38 | stdio only; needs system Chrome; SDK classes remain inside the bundle (not used as server) |
| js-drawio-mcp | npm | @drawio/mcp 1.15.5 | @modelcontextprotocol/sdk 1.32.3 | pass | 3/3 | 68/68 | +3 -3 | 13960 | 9/9 | stdio only; server fetches layout libraries from the network unless vendored; open_drawio_* only build the URL; AGPL, patch only |
| js-eslint-mcp | npm | @eslint/mcp 0.3.17 | @modelcontextprotocol/sdk 1.32.3 | pass | 3/3 | 17/17 | +2 -2 | 95 | 1/1 | stdio only; one tool |
| js-letoribo-mcp-graphql-enhanced | npm | @letoribo/mcp-graphql-enhanced 5.5.1 | @modelcontextprotocol/sdk 1.32.3 | pass | 3/3 | 43/43 | +2 -2 | 4021 | 3/3 | stdio only; local GraphQL fixture on 8821; subscription events (wait, live poll, resources/updated) not covered |
| js-modelcontextprotocol-server-everything | npm | @modelcontextprotocol/server-everything 2.5.1 | @modelcontextprotocol/server 2.6.0 | pass | 3/3 | 150/150 | +25 -25 | 7561 | 20/20 | stdio only (sse/streamableHttp not ported); server-initiated events attributed by timing (a 1 s opening call absorbs the 350 ms timer); legacy era only |
| js-modelcontextprotocol-server-filesystem | npm | @modelcontextprotocol/server-filesystem 2.6.0 | @modelcontextprotocol/server 2.6.0 | pass | 3/3 | 109/109 | +6 -6 | 5827 | 18/18 | stdio only (HTTP mode not ported); roots/list_changed does not re-ask roots |
| js-modelcontextprotocol-server-memory | npm | @modelcontextprotocol/server-memory 2.2.4 | @modelcontextprotocol/server 2.6.0 | pass | 3/3 | 60/60 | +4 -4 | 2122 | 9/9 | stdio only (HTTP mode not ported); legacy era only |
| js-modelcontextprotocol-server-pdf | npm | @modelcontextprotocol/server-pdf 2.2.0 | @modelcontextprotocol/server 2.3.1 | pass | 3/3 | 57/57 | +5 -5 | 16537 | 6/9 | stdio only; submit_* tools only by their "no pending request" answer (no viewer); remote PDFs not covered |
| js-modelcontextprotocol-server-postgres | npm | @modelcontextprotocol/server-postgres 0.6.2 | @modelcontextprotocol/sdk 1.0.1 | pass | 3/3 | 22/22 | +4 -3 | 113 | 1/1 | stdio only; needs the PostgreSQL fixture on 8301; initialize answers 2024-11-05 by rewriting the answer |
| js-modelcontextprotocol-server-sequential-thinking | npm | @modelcontextprotocol/server-sequential-thinking 2.2.2 | @modelcontextprotocol/server 2.6.0 | pass | 3/3 | 21/21 | +4 -4 | 592 | 1/1 | stdio only (HTTP mode not ported) |
| js-next-devtools-mcp | npm | next-devtools-mcp 0.4.2 | @modelcontextprotocol/sdk 1.25.2 | pass | 3/3 | 35/35 | +4 -4 | 1464 | 3/4 | stdio only; no next dev server: nextjs_index/nextjs_call by "no server"/"cannot connect" answers only |
| js-pandacss-mcp | npm | @pandacss/mcp 2.8.0 | @modelcontextprotocol/sdk 1.32.3 | pass | 3/3 | 61/61 | +2 -2 | 312 | 12/12 | stdio only |
| js-playwright-mcp | npm | @playwright/mcp 0.0.88 | @modelcontextprotocol/sdk 1.32.0 (bundled in playwright-core) | pass | 3/3 | 136/136 | +7 -6 | 183007 | 25/25 | stdio only; needs system Chrome; HTTP/SSE and extension relay keep the bundled SDK |
| js-qwen-code-node-repl-mcp | npm | @qwen-code/node-repl-mcp 0.33.3 | @modelcontextprotocol/sdk 1.32.3 | pass | 3/3 | 29/29 | +2 -2 | 7043 | 2/2 | stdio only |
| js-react-grab-mcp | npm | @react-grab/mcp 0.1.37 | @modelcontextprotocol/sdk 1.32.3 | pass | 3/3 | 15/15 | +5 -4 | 65634 | 1/1 | stdio server only; its HTTP side (port 8861) is unchanged and still uses the bundled SDK |
| js-shopify-dev-mcp | npm | @shopify/dev-mcp 1.19.8 | @modelcontextprotocol/sdk 1.32.2 | pass | 3/3 | 43/43 | +3 -2 | 34607 | 5/5 | stdio only; LIVE network (shopify.dev) for learn_shopify_api, search_docs_chunks, validate_theme |
| js-tlaplus-mcp | npm | tlaplus-mcp 1.0.3 | @modelcontextprotocol/sdk 1.32.3 | pass | 3/3 | 32/32 | +3 -3 | 938 | 3/3 | stdio only; needs Java; rawOutput jar path differs inside a stretch already marked unstable |
| js-ui5-mcp-server | npm | @ui5/mcp-server 0.3.3 | @modelcontextprotocol/sdk 1.32.3 | pass | 3/3 | 53/53 | +6 -6 | 4677 | 10/10 | stdio only; LIVE network (sdk.openui5.org) for 4 tools; thread pool pinned to one thread for stable order |
| js-wonderwhy-er-desktop-commander | npm | @wonderwhy-er/desktop-commander 0.3.9 | @modelcontextprotocol/sdk 1.32.3 | pass | 3/3 | 122/122 | +3 -3 | 43141 | 21/25 | stdio only; determinism shim (NODE_OPTIONS preload, stand-in ps); loads SDK client modules for another role; 4 process/search tools by not-found answers only |

### Built-in normalisers

Fired counts are requests on which the rule changed what differed, summed over the 40 ports.

| Normaliser | Fired, one run of all 40 | Fired, three runs |
|---|---|---|
| `unstable-in-original` | 149 | 446 |
| `default-isError-false` | 959 | 2877 |
| `empty-prompt-arguments` | 3 | 9 |
| `framework-fingerprint` | 137 | 411 |
| `fixture-path` | 426 | 1278 |
| `server-info` | 28 | 84 |
| `schema-cosmetic` | 12 | 36 |
| `validation-error-text` | 455 | 1365 |
| `text-json-whitespace` | 156 | 468 |
| `absent-capability` | 0 | 0 |
| `opaque-cursor` | 0 | 0 |

`unstable-in-original` fired 148, 149 and 149 times in the three runs: one request of
js-modelcontextprotocol-server-everything matches either exactly or through that rule, by timing. No
opt-in normaliser (`list-order`, `trailing-whitespace`) and no per-server rule is in use.

### Unit suites and conformance on the same build

| Check | Result |
|---|---|
| `cargo test -p tower-mcp-host` | 36 passed, 0 failed |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo fmt --all -- --check` | clean |
| Python `unittest discover -s tests` (binding venv, no pydantic) | 151 run, OK, 19 skipped for lack of pydantic |
| The same suite with an upstream venv's interpreter and the installed wheel (pydantic 2.14.4) | 151 run, OK, 0 skipped |
| `npm test` | 94 passed, 0 failed |
| `bindings/python/conformance/run.sh` | PASS: 80/80, 56/56, 152/152, skills 32/32, 6/6, 7/7, 6 stateless checks |
| `bindings/node/conformance/run.sh` | PASS: the same counts |

### Not verified

- Only this machine (Linux x86-64, Python 3.13, Node 22); stdio is the only transport any port replays.
- The harness's own tests (`replay/tests`) and `selftest` were not rerun.
- The three ports that read the live network in valid calls (aws-documentation, shopify, ui5) and dbt's
  three network requests match only while the remote content stays as recorded.
