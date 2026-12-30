# js-react-grab-mcp

Port of `@react-grab/mcp` 0.1.37 (npm tarball, https://github.com/aidenybai/react-grab; MIT, `LICENSE` kept)
from the `@modelcontextprotocol/sdk` copy compiled into its bundle to `@tower-mcp/server/sdk`, for the stdio
server (`react-grab-mcp --stdio`, what MCP clients are configured with).

The package ships one bundle with the SDK inside (`dist/server-Dq7nDNtU.cjs`), so the port is a patch of that
file: `createMcpServer` takes the `McpServer` class as an argument (default: the bundled one), and the stdio
branch passes the binding's `McpServer` and uses its `StdioServerTransport`.

Lines changed: +5 -4 (total 9; original 65634 lines, port 65635 lines)

## Not ported

The same process also serves `/mcp` (Streamable HTTP) next to its own `/context` and `/health` routes on one
Node HTTP listener, with one bundled-SDK server per HTTP session. That path is unchanged and still uses the
bundled SDK: the binding owns its HTTP listener and cannot be mounted as a route of the server's. Only the
stdio server, which is what the replay drives, runs on the binding.

## Running

`./apply.sh` writes the runnable port to the git-ignored `bindings/ports/upstream/_work/js-react-grab-mcp-port/`
(links to the upstream install, a patched copy of the server package, a copy of the binding; the entry's `prepare` step brings that copy up to date before every start, so a rebuild needs no rerun). `@modelcontextprotocol/*` is left out of the tree. The SDK is also inside the
bundle, so that alone proves nothing: with the constructors of the bundled `Protocol`, `McpServer`,
`StdioServerTransport`, `StreamableHTTPServerTransport` and `WebStandardStreamableHTTPServerTransport`
patched to throw, the replay still passed 15/15 (a one-off check, not part of `port.patch`).

Both entries start the server through `with-context.mjs`, which waits for `/health`, posts `context.json` to
`/context` (what the browser extension does) and then hands stdin over. The HTTP side listens on port 8861.

`python3 bindings/ports/replay/replay.py check-port bindings/ports/npm/js-react-grab-mcp`

## Cases

One tool, `get_element_context`: the first call returns the posted context, the second finds none (the
server clears it once read); invalid calls are the harness's. No network, no credentials.

## Rules

`rules.json` is empty.
