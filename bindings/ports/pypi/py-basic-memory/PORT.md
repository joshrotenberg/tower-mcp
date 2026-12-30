# basic-memory on tower-mcp

Origin: PyPI `basic-memory` 1.1.0, **AGPL-3.0-or-later** (`LICENSE`, copied from the wheel). Framework of the
original: standalone `fastmcp` 4.2.6.

Because of the licence, and because the package is 133,791 lines, nothing of upstream is copied here: the port
is `port.patch`, which is a derived work of basic-memory under the same licence. `./apply.sh` copies the
installed package from `bindings/ports/upstream/pypi/basic-memory/.venv` to
`bindings/ports/upstream/_work/py-basic-memory-port/` (git-ignored) and applies the patch; that directory is
what `port.json` runs. Run `./apply.sh` and `./fetch-model.sh` once after checkout.

Lines changed: +81 -75 (total 156; original 133791 lines, port 133797 lines)

## What changed

- Import lines in 43 files: `fastmcp...` → `tower_mcp.fastmcp...`, `mcp.types` → `tower_mcp.types`.
- `cli/commands/mcp.py` (+7 -1), HTTP transports only: upstream passes `host_origin_protection="auto"` to
  `mcp.run`, which the shim would ignore. The port passes `allowed_hosts=[localhost, 127.0.0.1, [::1], <host>]`
  on a loopback bind instead, and the engine checks `Origin` by itself.

The files of the package that are MCP *clients* (the `tau` extension data) still import `mcp`; they are not
part of the server and are left as upstream.

## FastMCP features the server uses

A tool-call middleware (turns tool failures into structured error results), `Visibility` transforms (hides
`bm_project_delete` by default), `Context | None` parameters, `mcp.get_tool(...).parameters`,
resource templates with `{ref*}` (a variable that spans slashes), skill providers
(`skill://.../SKILL.md` and `_manifest` resources), `FileResource`, prompts with `Annotated[...]` arguments.
All served by the binding's `tower_mcp.fastmcp` surface.

## How it runs

`port.json` runs `python -m basic_memory.cli.main mcp` (stdio) with the upstream venv's interpreter and the
work directory first on `PYTHONPATH`. `fastmcp` and `mcp` are not imported by the port (`sys.modules` checked
after importing the server and tool modules). Upstream names no version and FastMCP then reports its own
(4.2.6); the port reports that of the `fastmcp` package found installed next to the port (the binding reads the version from the package's `.dist-info` directory name and imports nothing); a server installed without that package passes `version="4.2.6"` to the constructor or sets `TOWER_MCP_SERVER_VERSION`.

Environment shared by the original and the port, and why:

- `HOME=${TMPDIR}/home`, proxies pointed at a closed local port, `BASIC_MEMORY_AUTO_UPDATE=false`: nothing
  leaves the machine, nothing touches the real home directory.
- `FASTEMBED_CACHE_PATH`, `HF_HUB_OFFLINE=1`: semantic search is always on upstream and needs the embedding
  model `BAAI/bge-small-en-v1.5` (65 MB). `./fetch-model.sh` downloads it once from Hugging Face into
  `bindings/ports/upstream/_work/py-basic-memory-fastembed/` (git-ignored); the replay itself is offline.
- `BASIC_MEMORY_INDEX_CHANGES=false`: the file watcher is off, so notes are indexed only by the tool calls.
- `BASIC_MEMORY_SQLITE_WAL_AUTOCHECKPOINT=1`: keeps the database size the info resource prints from depending
  on when the write-ahead log was last folded in.
- `start.sh` preloads `fake_clock.c`. The wall clock starts in the second 2026-01-03T00:00:00Z and moves one
  microsecond per read, and files changed during the run report that date as their times. The clock has to
  move: with a clock that stands still, upstream never clears a note's "not embedded yet" mark (it compares
  time stamps with `<`). **It starts at a fraction of the second that differs from run to run, on purpose**:
  the recorder runs the original four times and so sees that the microseconds of a `created_at` differ, and
  the harness then does not compare them (`unstable-in-original`). The count of clock reads before a note is
  written is the framework's business and differs between FastMCP and the binding, so those microseconds
  cannot be made equal. Dates, hours, minutes and seconds are compared.

## Cases

The server lists 16 tools. All 16 have hand-written valid calls that succeed, plus invalid ones; the harness's
synthesised valid calls are turned off (`"auto": false`) because they would write notes under names that
disturb the later cases. The `$sequence` creates a project, runs one semantic search to load the model, and
writes seven notes (links only after their targets exist); the tool cases then read, search, edit, move and
delete them. The three resource templates and the prompts have explicit arguments. No rules.

Case order is shaped by an upstream race, not by the port: a new note is embedded from two background paths
that can collide (a UNIQUE-constraint failure on `search_vector_chunks`), after which every search appends a
"Semantic results current as of ..." notice. It is most likely while the model is loading or when one note is
edited several times in a row, so the cases load the model first and spread edits over different notes.

## Not ported / not verified

- `bm_project_delete` is hidden by default upstream and is not listed, so it is not called.
- The middleware's `on_initialize` hook is not called by the binding; basic-memory uses it only to remember the
  client's name and falls back to the session's client parameters.
- `skills/list` (protocol 2026-07-28) is not served; at 2025-11-25, which the replay speaks, FastMCP refuses it
  too. Skill *resources* are served and compared.
- The note-backed skill provider is asked for its skills at start and after each tool call, not on every list
  request as FastMCP does; the cases have no note that is a skill.
- The file watcher (off in the replay) and the HTTP transports. The latter checked by hand on port 8782:
  no `Origin` → 200, foreign `Origin` → 403, foreign `Host` → 400.
- Under heavy CPU load the upstream race above can still show; the recording then differs from run to run for
  the original itself. Final state: four recording runs agree, and the port matched the recording in every
  replay run made.
- Cloud mode, sync, and the rest of the CLI are untouched and untested.
