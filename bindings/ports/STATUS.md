# Port replay status

Generated 2026-12-30T06:51:51+00:00 by `bindings/ports/replay/report.py` (every replay re-run).

**40 of 40 ports pass their recorded replay with no waiver.** 0 more pass only with hand-written waivers, 0 fail, 0 have no result. 40 pass with every required file present.

**A pass is not identical bytes.** Of 3660 requests, 3660 matched; 2980 (81%) were answered byte-for-byte as recorded, and 680 matched only after a named normaliser rewrote both sides. "Byte-for-byte" means the answer and its notifications are the same JSON values as the recording before any normaliser runs (object key order and the spelling of a number aside; every string, the text of every content block included, character for character). The normalisers and what each one forgives are in `replay/README.md`.

| Ecosystem | Ports | Pass | With waivers | Fail | Requests | Matched | Byte-for-byte | Matched only normalised |
|---|---|---|---|---|---|---|---|---|
| npm | 20 | 20 | 0 | 0 | 1275 | 1275 | 1007 (79%) | 268 |
| pypi | 20 | 20 | 0 | 0 | 2385 | 2385 | 1973 (83%) | 412 |

## Per port

| Ecosystem | Server | Replay | Matched / total | Byte-for-byte | Normalisers fired (requests) | Per-server rules | Tools | Skipped | Lines changed | Problems |
|---|---|---|---|---|---|---|---|---|---|---|
| npm | js-bytebase-dbhub | PASS | 34 / 34 | 34 (100%) | none | none | 2 | 0 | +5 -5 |  |
| npm | js-chrome-devtools-mcp | PASS | 166 / 166 | 129 (78%) | fixture-path x36, unstable-in-original x3, validation-error-text x1 | none | 38 | 0 | +2 -2 |  |
| npm | js-drawio-mcp | PASS | 68 / 68 | 55 (81%) | fixture-path x11, server-info x1, unstable-in-original x1 | none | 9 | 0 | +3 -3 |  |
| npm | js-eslint-mcp | PASS | 17 / 17 | 13 (76%) | fixture-path x4 | none | 1 | 0 | +2 -2 |  |
| npm | js-letoribo-mcp-graphql-enhanced | PASS | 43 / 43 | 41 (95%) | server-info x1, unstable-in-original x1 | none | 3 | 0 | +2 -2 |  |
| npm | js-modelcontextprotocol-server-everything | PASS | 150 / 150 | 138 (92%) | fixture-path x4, validation-error-text x8 | none | 20 | 0 | +25 -25 |  |
| npm | js-modelcontextprotocol-server-filesystem | PASS | 109 / 109 | 57 (52%) | fixture-path x48, server-info x1, unstable-in-original x3, validation-error-text x1 | none | 18 | 0 | +6 -6 |  |
| npm | js-modelcontextprotocol-server-memory | PASS | 60 / 60 | 60 (100%) | none | none | 9 | 0 | +4 -4 |  |
| npm | js-modelcontextprotocol-server-pdf | PASS | 57 / 57 | 43 (75%) | fixture-path x10, server-info x1, unstable-in-original x4, validation-error-text x1 | none | 9 | 0 | +5 -5 |  |
| npm | js-modelcontextprotocol-server-postgres | PASS | 23 / 23 | 22 (96%) | server-info x1 | none | 1 | 0 | +4 -3 |  |
| npm | js-modelcontextprotocol-server-sequential-thinking | PASS | 21 / 21 | 21 (100%) | none | none | 1 | 0 | +4 -4 |  |
| npm | js-next-devtools-mcp | PASS | 35 / 35 | 32 (91%) | fixture-path x2, server-info x1 | none | 4 | 0 | +4 -4 |  |
| npm | js-pandacss-mcp | PASS | 61 / 61 | 47 (77%) | fixture-path x7, validation-error-text x7 | none | 12 | 0 | +2 -2 |  |
| npm | js-playwright-mcp | PASS | 137 / 137 | 92 (67%) | fixture-path x42, unstable-in-original x28, validation-error-text x2 | none | 25 | 0 | +7 -6 |  |
| npm | js-qwen-code-node-repl-mcp | PASS | 29 / 29 | 27 (93%) | fixture-path x1, unstable-in-original x1, validation-error-text x1 | none | 2 | 0 | +2 -2 |  |
| npm | js-react-grab-mcp | PASS | 15 / 15 | 14 (93%) | validation-error-text x1 | none | 1 | 0 | +5 -4 |  |
| npm | js-shopify-dev-mcp | PASS | 43 / 43 | 39 (91%) | fixture-path x2, unstable-in-original x3 | none | 5 | 0 | +3 -2 |  |
| npm | js-tlaplus-mcp | PASS | 32 / 32 | 24 (75%) | fixture-path x7, server-info x1, unstable-in-original x7 | none | 3 | 0 | +3 -3 |  |
| npm | js-ui5-mcp-server | PASS | 53 / 53 | 39 (74%) | fixture-path x11, validation-error-text x3 | none | 10 | 0 | +6 -6 |  |
| npm | js-wonderwhy-er-desktop-commander | PASS | 122 / 122 | 80 (66%) | fixture-path x22, unstable-in-original x18, validation-error-text x5 | none | 25 | 0 | +3 -3 |  |
| pypi | py-awslabs-aws-documentation-mcp-server | PASS | 43 / 43 | 41 (95%) | schema-cosmetic x1, server-info x1 | none | 5 | 0 | +4 -4 |  |
| pypi | py-awslabs-aws-iac-mcp-server | PASS | 60 / 60 | 34 (57%) | framework-fingerprint x26, server-info x1, unstable-in-original x2 | none | 9 | 0 | +8 -8 |  |
| pypi | py-basic-memory | PASS | 226 / 226 | 157 (69%) | fixture-path x6, framework-fingerprint x61, server-info x1, unstable-in-original x24, validation-error-text x1 | none | 16 | 0 | +81 -75 |  |
| pypi | py-chroma-mcp | PASS | 80 / 80 | 76 (95%) | schema-cosmetic x1, server-info x1, unstable-in-original x2 | none | 13 | 0 | +1 -1 |  |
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
| pypi | py-office-powerpoint-mcp-server | PASS | 221 / 221 | 199 (90%) | fixture-path x19, schema-cosmetic x1, server-info x1, validation-error-text x1 | none | 37 | 0 | +16 -16 |  |
| pypi | py-office-word-mcp-server | PASS | 336 / 336 | 297 (88%) | fixture-path x36, framework-fingerprint x2, server-info x1, unstable-in-original x1 | none | 54 | 0 | +2 -2 |  |
| pypi | py-postgres-mcp | PASS | 82 / 82 | 80 (98%) | schema-cosmetic x1, server-info x1 | none | 9 | 0 | +6 -6 |  |
| pypi | py-serena-agent | PASS | 45 / 45 | 37 (82%) | fixture-path x6, schema-cosmetic x1, server-info x1, unstable-in-original x2 | none | 3 | 0 | +10 -10 |  |

## Normalisers

Requests on which each rule changed what differed (a request can need more than one).

| Normaliser | npm | pypi | All |
|---|---|---|---|
| `empty-prompt-arguments` | 0 | 3 | 3 |
| `fixture-path` | 207 | 218 | 425 |
| `framework-fingerprint` | 0 | 137 | 137 |
| `schema-cosmetic` | 0 | 12 | 12 |
| `server-info` | 7 | 20 | 27 |
| `unstable-in-original` | 69 | 58 | 127 |
| `validation-error-text` | 30 | 3 | 33 |

## Binding

The build each port loaded, read from the running server (`/proc/<pid>/maps`) by the replay, against what the tree builds now. `native` is the sha256 of the addon / `_native` module; `package` is a sha256 over the JavaScript / Python files of the package next to it. A port that ran on another build is reported as FAIL above, whatever its replay said.

| Binding | Current native | Current package | Ports on it | Other builds | Problems |
|---|---|---|---|---|---|
| node (npm) | `bbdc016c4de7c883f71322a33e143321aab355b82c5e58e2114d88575ef965cd` | `1d1232c4b82c5f40f863d7c66943cd58ff0daaf5d9e5cc84d4d664f85f3213e1` | 20 of 20 | none |  |
| python (pypi) | `3ccd7d330c359a33d491530e2a77c5bcec0c5bac3baafc1b9a463b06a29f988e` | `1c0f1671f37fb62a5fb2f4feac5e98796e723afd73879166365761089517644a` | 20 of 20 | none |  |

Wheel: `tower_mcp-0.1.0-cp310-abi3-manylinux_2_38_x86_64.whl`, sha256 `67eed944ee376a8d8a8cce3cb32fac858d9f6927c37f0faa25243d16ef57ff47`.

<!-- report.py writes everything above this line; what follows is kept as it is -->

## State of this file (written by hand, 2026-12-30)

Everything above the line is `report.py --verify`'s output: one more run of all 40 ports, made after
the three runs below, on the same build.

- **Build.** Node addon `tower-mcp.linux-x64-gnu.node` sha256 `bbdc016c4de7...75ef965cd`; wheel
  `tower_mcp-0.1.0-cp310-abi3-manylinux_2_38_x86_64.whl` sha256 `67eed944ee37...ef57ff47`, its `_native`
  module `3ccd7d330c35...a29f988e`. Both built from the working tree this file is part of. The wheel was
  force-reinstalled into all 20 upstream venvs, and every generated tree (`upstream/_work/*-port`) was
  deleted and made again with the ports' `apply.sh` / `setup.sh`.
- **Which build each port ran on** is no longer taken on trust: every replay reads from the running
  server which addon or `_native` module it had loaded, and the `Binding` section above compares that
  with the build. All 40 ran on the build named here.
- **Runs.** `replay.py check-port <dir>` three times per port, at most three different servers at once:
  40 of 40 ports passed 3 of 3 (table below), 3,660 requests per run, all matched, 2,980 of them
  byte-for-byte in every run. No waiver; every `rules.json` is empty; no opt-in normaliser is in use.
- **Recordings.** 17 npm sessions were recorded again from their originals (`check-port --rerecord`),
  because they predated `keyOrder: as-sent` (the harness now sends arguments in the order of the
  cases, and such a recording made the original itself need `validation-error-text`). The three other
  npm sessions and all 20 pypi sessions are unchanged, and their ports passed against them. One recording changed for
  a second reason: js-playwright-mcp's cases navigated to a missing file and then navigated again at
  once. In the original as in the port that second navigation is sometimes interrupted by the browser's
  error page (1 of 30 runs each on a busy machine), and every later ref then has another frame number.
  The failing navigation is now followed by a wait for the error page (0 of 30 each); see its PORT.md.
- **What a pass still forgives** is in the `Normalisers` table above.

### Three runs per port

| Port | Runs passed | Verdict | Matched | Byte-for-byte |
|---|---|---|---|---|
| js-bytebase-dbhub | 3/3 | pass | 34/34 | 34 |
| js-chrome-devtools-mcp | 3/3 | pass | 166/166 | 129 |
| js-drawio-mcp | 3/3 | pass | 68/68 | 55 |
| js-eslint-mcp | 3/3 | pass | 17/17 | 13 |
| js-letoribo-mcp-graphql-enhanced | 3/3 | pass | 43/43 | 41 |
| js-modelcontextprotocol-server-everything | 3/3 | pass | 150/150 | 138 |
| js-modelcontextprotocol-server-filesystem | 3/3 | pass | 109/109 | 57 |
| js-modelcontextprotocol-server-memory | 3/3 | pass | 60/60 | 60 |
| js-modelcontextprotocol-server-pdf | 3/3 | pass | 57/57 | 43 |
| js-modelcontextprotocol-server-postgres | 3/3 | pass | 23/23 | 22 |
| js-modelcontextprotocol-server-sequential-thinking | 3/3 | pass | 21/21 | 21 |
| js-next-devtools-mcp | 3/3 | pass | 35/35 | 32 |
| js-pandacss-mcp | 3/3 | pass | 61/61 | 47 |
| js-playwright-mcp | 3/3 | pass | 137/137 | 92 |
| js-qwen-code-node-repl-mcp | 3/3 | pass | 29/29 | 27 |
| js-react-grab-mcp | 3/3 | pass | 15/15 | 14 |
| js-shopify-dev-mcp | 3/3 | pass | 43/43 | 39 |
| js-tlaplus-mcp | 3/3 | pass | 32/32 | 24 |
| js-ui5-mcp-server | 3/3 | pass | 53/53 | 39 |
| js-wonderwhy-er-desktop-commander | 3/3 | pass | 122/122 | 80 |
| py-awslabs-aws-documentation-mcp-server | 3/3 | pass | 43/43 | 41 |
| py-awslabs-aws-iac-mcp-server | 3/3 | pass | 60/60 | 34 |
| py-basic-memory | 3/3 | pass | 226/226 | 157 |
| py-chroma-mcp | 3/3 | pass | 80/80 | 76 |
| py-code-review-graph | 3/3 | pass | 153/153 | 111 |
| py-dbt-mcp | 3/3 | pass | 77/77 | 65 |
| py-duckduckgo-mcp-server | 3/3 | pass | 43/43 | 41 |
| py-excel-mcp-server | 3/3 | pass | 315/315 | 227 |
| py-jupyter-mcp-server | 3/3 | pass | 111/111 | 98 |
| py-markitdown-mcp | 3/3 | pass | 25/25 | 24 |
| py-mcp-brasil | 3/3 | pass | 299/299 | 270 |
| py-mcp-clickhouse | 3/3 | pass | 44/44 | 28 |
| py-mcp-server-calculator | 3/3 | pass | 20/20 | 18 |
| py-mcp-server-fetch | 3/3 | pass | 32/32 | 29 |
| py-mcp-server-git | 3/3 | pass | 134/134 | 104 |
| py-mcp-server-time | 3/3 | pass | 39/39 | 37 |
| py-office-powerpoint-mcp-server | 3/3 | pass | 221/221 | 199 |
| py-office-word-mcp-server | 3/3 | pass | 336/336 | 297 |
| py-postgres-mcp | 3/3 | pass | 82/82 | 80 |
| py-serena-agent | 3/3 | pass | 45/45 | 37 |

### Checks on the same build

| Check | Result |
|---|---|
| `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings` (in `bindings/`) | clean |
| `cargo test --workspace --release` (in `bindings/`) | 46 passed, 0 failed |
| `npm test` (in `bindings/node`) | 408 passed, 0 failed |
| Python `unittest discover -s tests`: binding venv (no pydantic) | 168 run, OK, 21 skipped for lack of pydantic |
| The same with Python 3.10 and with 3.13, pydantic installed, `PYTHONPATH=python` | 168 run, OK, 0 skipped, each |
| `replay/` unit tests (`python3 -m unittest`) and `replay.py selftest` | 149 run, OK; selftest PASS |
| `bindings/python/conformance/run.sh`, `bindings/node/conformance/run.sh` | PASS each: 80/80, 56/56, 152/152, skills 32/32, 6/6, 7/7, 6 stateless checks |

### Not verified

- Only this machine (Linux x86-64, Python 3.13 in the upstream venvs, Node 22). stdio is the only
  transport any port replays.
- The three ports that read the live network in valid calls (js-shopify-dev-mcp, js-ui5-mcp-server, and
  three requests of py-dbt-mcp) match only while the remote content stays as recorded.
- js-playwright-mcp: an independent check had seen one answer of the port differ in 4 of 12 runs, never
  of the original. That was not reproduced as a difference between port and original: with the cases as
  they were, both showed the interrupted navigation at the same rate. The cases no longer provoke it;
  whether that removes what the check saw can only be told by running that check again.

## What "lines changed" does not count

`Lines changed` is the diff between the original server's source and the port's. A small number there is
possible only because of code that the number leaves out:

| What | Where | Lines (`wc -l`, 2026-12-30) |
|---|---|---|
| The Python layer that stands in for FastMCP 3.x / 4.x and the mcp SDK 1.x / 2.x | `bindings/python/python` (66 `.py` files) | 7,275 |
| The JavaScript layer that stands in for `@modelcontextprotocol/sdk` | `bindings/node/*.js`, `*.mjs` (12 files) | 3,602 |
| The host both sit on (spec, compatibility layer) | `bindings/core/src` | 5,245 |
| The two native modules | `bindings/python/src`, `bindings/node/src` | 952 + 698 |

Nor does it count environment. Nine Python entries (`port.json`) used to set a variable that told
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

## History

- 2026-12-30, first integration rerun (commit `7d0e375`): three runs of every port from one build; 37
  passed with the recordings as committed, 40 after three stale recordings were made again
  (py-mcp-server-time, py-postgres-mcp, py-awslabs-aws-documentation-mcp-server; all three were then made
  reproducible: frozen clock, named constraints and a database per run, recorded remote responses).
- 2026-12-30, fidelity pass: `text-json-whitespace` became opt-in and unused; the Python layer spells JSON
  text, `isError: false` and four refusals as the originals do; the nine version variables left the
  entries. pypi byte-for-byte went from 856 to 1,122 and then 1,973 of about 2,385.
- 2026-12-30, this state: an independent check found five npm ports running on a stale copy of the
  binding. The copies are now brought up to date by the harness before every start, the build a port
  loaded is recorded and checked by `report.py`, the harness marks key order that varies inside JSON
  text and composes `server-install-path` with `unstable-in-original`, handlers of the Node binding
  start in arrival order over stdio, and 17 npm sessions were recorded again.
