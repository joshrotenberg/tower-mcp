# office-word-mcp-server on tower-mcp

Origin: PyPI `office-word-mcp-server` 1.1.11 (https://github.com/GongRzhe/Office-Word-MCP-Server), MIT
(`LICENSE`, copied from the wheel). Framework of the original: FastMCP 4.2.12.

The package is 5,939 lines, so the port is `port.patch` against the installed package. `./apply.sh` writes
the runnable port to `bindings/ports/upstream/_work/py-office-word-mcp-server-port/` (git-ignored), which is
what `port.json` runs. Run it once after checkout.

Lines changed: +2 -2 (total 4; original 5939 lines, port 5939 lines)

## What changed

Two import lines in `word_document_server/main.py`: `from fastmcp import FastMCP` →
`from tower_mcp.fastmcp import FastMCP` (it appears twice). Nothing else.

## How it runs

`port.json` runs `python -m word_document_server.main` with the upstream venv's interpreter and the work
directory first on `PYTHONPATH`. The original gives its server no
version and FastMCP then reports its own (4.2.12); the port reports that of the `fastmcp` package found installed next to the port (the binding reads the version from the package's `.dist-info` directory name and imports nothing); a server installed without that package passes `version="4.2.12"` to the constructor or sets `TOWER_MCP_SERVER_VERSION`. FastMCP and the SDK are not imported: after importing the module
and registering the 54 tools, `sys.modules` holds no `fastmcp`, `mcp` or `mcp_types` module.

Every tool of this server is a plain `def` that returns the coroutine of an `async def`; FastMCP awaits it,
and so does the binding now.

## Cases

All 54 tools have hand-written calls on documents in the fixture directory (`cases.json`, 131 cases): a
sequence builds `report.docx` and `notes.docx`, then each tool is called on them with a call that works and
one that does not (missing file, bad index, unknown style, wrong password).

Worth knowing when reading the session:

- `replace_block_between_manual_anchors` answers "Start anchor 'START' not found" although the paragraph is
  there. That is upstream: it compares with `CT_P.tag`, which on the class is an lxml descriptor and never
  equals a tag. The port answers the same.
- `unprotect_document` on a document that is not encrypted fails with "module 'msoffcrypto.exceptions' has no
  attribute 'InvalidFormatError'", and `delete_footnote_from_document` answers "Footnote 1 not found"; both
  are upstream's answers too.
- `convert_to_pdf` succeeds here because LibreOffice is installed; without it both sides would report the
  missing converter.
- One request differs between the two recordings of the original (`insert_line_or_paragraph_near_text` prints
  the address of a style object); the harness leaves it out of the comparison by itself.

No rules.

## Not verified

- The documents are compared through what the tools say about them (`get_document_text`, `get_document_outline`,
  `get_document_xml`, `find_text_in_document` and the tools' own messages), read early in the session. The
  `.docx` files left at the end, after the table and footnote edits, are not compared byte for byte.
- The `sse` and `streamable-http` transports the server can be started with through `MCP_TRANSPORT`.
