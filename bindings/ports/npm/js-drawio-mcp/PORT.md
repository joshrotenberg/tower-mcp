# @drawio/mcp 1.15.5 on @tower-mcp/server

Origin: npm `@drawio/mcp` 1.15.5 (https://github.com/jgraph/drawio-mcp, the published gitHead
d6e6e6d1f0; upstream has no tags). Licence: AGPL-3.0-only (`LICENSE` copied here). Because of the
licence nothing of the upstream source is copied into this repository: the port is `port.patch`
(three changed lines and their context, which are upstream's and stay under AGPL-3.0-only) against the
installed package. Framework of the original: `@modelcontextprotocol/sdk` 1.32.3, low-level `Server`
with `setRequestHandler`.

Ported file: `src/index.js` of the published package (plain JavaScript; the package has no build step).

Lines changed: +3 -3 (total 6; original 13960 lines, port 13960 lines)

- the three imports: `@modelcontextprotocol/sdk/...` -> `@tower-mcp/server/sdk/...`.

Run: `./apply.sh` (copies the installed package's `src/`, `vendor/`, `package.json` and `LICENSE` to
the git-ignored `bindings/ports/upstream/_work/js-drawio-mcp-port/`, applies `port.patch`, links the
upstream install's packages and `bindings/node` as its `node_modules/`), then
`python3 bindings/ports/replay/replay.py check-port bindings/ports/npm/js-drawio-mcp`.

The SDK is not loaded by the port: a module hook that records every ESM resolution and CommonJS load
found 0 files of `@modelcontextprotocol/*` in the port process.

Both servers run with a fresh HOME per run and `DRAWIO_ICON_SERVICE_URL=off` (the documented switch;
without it `search_shapes` also asks icons.diagrams.net). Network: the server fetches its ELK, libavoid
and shape-index files from viewer.diagrams.net / jsdelivr into a cache under HOME and falls back to the
copies in `vendor/`; both runs of the original and the port answered the same either way. No browser
exists here, so the three `open_drawio_*` tools build the URL, fail to start `xdg-open` (stderr only)
and return the same text in both.

Cases (all 9 tools have valid calls; no binding change was needed):
- `open_drawio_xml`: a two-node graph plain, dark + lightbox, with the ELK layout pass, with libavoid
  routing, and broken XML; `open_drawio_csv`; `open_drawio_mermaid`: flowchart, flowchart with
  `postLayout: "elk"`, sequence diagram;
- `get_drawio_reference`: both formats;
- `create_drawio_file`: new file, the same path again (exists), ELK + libavoid, missing folder;
- `list_pages`, `get_page` (by index, name, id, out of range), `set_page` (replace, refused content) on
  `fixture/two-pages.drawio` and on the file made by `create_drawio_file`;
- `search_shapes`: two queries with hits, one with a limit.
The live editor (`DRAWIO_LIVE_EDITOR`, the tenth tool `get_editor_selection`) is off by default and
not covered. One value is unstable in the original and excused by the harness's own rule: the random
page id of a newly created file in `list_pages`.

`rules.json` is empty.
