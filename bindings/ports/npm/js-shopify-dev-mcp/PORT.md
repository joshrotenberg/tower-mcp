# js-shopify-dev-mcp

Port of `@shopify/dev-mcp` 1.19.8 (npm tarball; ISC, `LICENSE` kept) from the `@modelcontextprotocol/sdk`
copy compiled into its bundle to `@tower-mcp/server/sdk`.

The package ships a bundle with the SDK inside (`dist/index.js`), so the port is a patch of that file: one
import of the binding's `McpServer` and `StdioServerTransport`, and the two `new` expressions that
constructed the bundled classes (`Md`, `Fd`) construct the binding's.

Lines changed: +3 -2 (total 5; original 34607 lines, port 34608 lines)

## Running

`./apply.sh` writes the runnable port to the git-ignored `bindings/ports/upstream/_work/js-shopify-dev-mcp-port/`
(links to the upstream install, a patched copy of the server package, a copy of the binding; the entry's `prepare` step brings that copy up to date before every start, so a rebuild needs no rerun). `@modelcontextprotocol/*` is left out of the tree. The SDK is also inside the
bundle, so that alone proves nothing: with the constructors of the bundled `Protocol` (`dl`), `McpServer`
(`Md`), `StdioServerTransport` (`Fd`) and Streamable HTTP transport (`Id`) patched to throw, the replay still
passed 43/43 (a one-off check, not part of `port.patch`).

`python3 bindings/ports/replay/replay.py check-port bindings/ports/npm/js-shopify-dev-mcp`

Both entries set `OPT_OUT_INSTRUMENTATION=true` (no usage reports), a temporary `HOME`, and the six
host-session variables the server reads (`CLAUDE_SESSION_ID`, `CLAUDE_CODE_SESSION_ID`, `CODEX_SESSION_ID`,
`CODEX_THREAD_ID`, `CURSOR_SESSION_ID`, `COPILOT_SESSION_ID`) to empty: the `feedback` tool answers
differently when one of them is set, so a recording would otherwise depend on the shell it was made in.

## Cases

Five tools, all with a successful valid call and invalid calls, and one prompt. `fixture/theme` is a small
theme with a valid snippet, a broken section and a layout for `validate_theme`; GraphQL is validated against
the schemas the package carries.

Network: `learn_shopify_api` and `search_docs_chunks` fetch from shopify.dev, and `validate_theme` downloads
the theme docs into `HOME` on first use. The recording needs the network; answers that differ between the
two recordings of the original are marked unstable by the harness (3 requests). No credentials.

## Rules

`rules.json` is empty.
