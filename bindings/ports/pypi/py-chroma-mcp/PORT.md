# chroma-mcp on tower-mcp

Origin: PyPI `chroma-mcp` 0.2.6 (https://github.com/chroma-core/chroma-mcp), Apache-2.0 (`LICENSE` is the
wheel's). Framework of the original: the official SDK's `FastMCP`, mcp 1.6.0 (the package pins it).

`chroma_mcp/` is the whole upstream package (2 files) with one line of `server.py` changed.

Lines changed: +1 -1 (total 2; original 590 lines, port 590 lines)

## What changed

- `server.py`: `from mcp.server.fastmcp import FastMCP` is `from tower_mcp.mcp.server.fastmcp import FastMCP`.

## How it runs

`port.json` runs `python -c "from chroma_mcp import main; main()" --client-type ephemeral` (the package's
console script) with the upstream venv's interpreter and this directory on `PYTHONPATH`.
The original reports the SDK's version (1.6.0); the port reports that of the `mcp` package found installed next to the port (the binding reads the version from the package's `.dist-info` directory name and imports nothing); a server installed without that package passes `version="1.6.0"` to the constructor or sets `TOWER_MCP_SERVER_VERSION`. The binding takes from that version
that this is mcp before 1.10 (no `outputSchema`, no `structuredContent`, results that JSON cannot hold
written with `str()`) and before 1.7 (`initialize` answers `2024-11-05`). `OMP_NUM_THREADS=1` is set for the
original and the port alike, for the embedding model. The SDK is not imported: after `initialize`,
`tools/list` and a call, `sys.modules` of the port holds no `mcp`, `mcp.*` or `fastmcp` module.

## Cases

All 13 tools, hand-written (`"auto": false` for the valid calls, since the store is built up in order):
one collection `docs` is created, three documents added with one metadata key each, their embeddings
replaced by fixed 384-number vectors, then queried, read, peeked, counted, updated, deleted; collection
info, modify, list and delete. The harness adds the invalid calls.

- `chroma_fork_collection` is covered by its error only: the ephemeral client answers "Collection forking
  is not implemented for Local Chroma" in the original too.
- `chroma_create_collection` answers with a Python object's address; the two recordings differ there and
  the harness excuses those tokens (`unstable-in-original`, 2 requests).
- Embeddings computed by the bundled model differ in the last digits from run to run, documents with
  several metadata keys are printed in changing key order, and several collections are listed in changing
  order. The cases avoid all three: the stored vectors are fixed ones, each document has one metadata
  key, and one collection exists while listing. `chroma_query_documents` still embeds the query text with
  the model; its answers were the same in three recordings in a row.

No rules.

## Needed from the binding

- `SDK1LegacyConventions`, chosen by the stated version (see above), and the `handshakeVersions` spec key
  for the `2024-11-05` answer. The engine does not speak 2024-11-05: only the answer to `initialize` says
  so (see `bindings/ENGINE_PROPOSALS.md`); over HTTP that does not work.

## Not verified

Only `--client-type ephemeral`. The persistent, http and cloud clients, and the embedding functions that
need API keys, were not run. The server has only stdio.
