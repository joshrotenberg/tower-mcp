# @modelcontextprotocol/server-everything on @tower-mcp/server

Origin: npm `@modelcontextprotocol/server-everything` 2.5.1 (repository
https://github.com/modelcontextprotocol/servers, `src/everything`), built on `@modelcontextprotocol/server` 2.6.0.
Licence: see `LICENSE` (the upstream file, unchanged).

What is ported: the compiled entry. The package publishes only `dist/` (plain, unbundled ES modules, and the
`docs/*.md` its resources serve); no TypeScript source was staged. The package is over 7,000 lines, so the port
is kept as a patch: `port.patch` is the unified diff against the published `dist/` (as `server/`), and
`apply.sh` builds the runnable port in `bindings/ports/upstream/_work/js-modelcontextprotocol-server-everything-port`
(git-ignored).

Lines changed: +25 -25 (total 50; original 7561 lines, port 7561 lines)

Every change is an import specifier, in 24 files: `@modelcontextprotocol/server/stdio` ->
`@tower-mcp/server/v2/stdio`, `@modelcontextprotocol/server` -> `@tower-mcp/server/v2`,
`@modelcontextprotocol/node` -> `@tower-mcp/server/v2/node`. Nothing else is touched.

## Running

    bindings/ports/npm/js-modelcontextprotocol-server-everything/apply.sh
    python3 bindings/ports/replay/replay.py check-port bindings/ports/npm/js-modelcontextprotocol-server-everything

Both sides are started over stdio through `env -i` with only `PATH` and `HOME` set (`original.json`,
`port.json`): the `get-env` tool returns the server's whole environment and sessions are committed, so the
servers are given nothing of the machine's environment (so the time zone is UTC and the locale `en-US`). `/opt/node22/bin` in that `PATH` is where `node` is on
the machine the session was recorded on.

## Checked

- Replay (`cases.json`): every list method; all 20 tools a 2025-11-25 client with roots, sampling and
  elicitation is offered, each with a valid call (hand-written ones for 12 of them, the generated ones for the
  tools without arguments) and the generated invalid calls; every listed resource and every template (text,
  blob, collection, item; found and not found); subscribe and unsubscribe of every listed resource; every
  completion; every prompt with and without its optional arguments; unknown tool / resource / prompt.
- Server-to-client requests are part of what is compared: `roots/list` (the server's own, 350 ms after the
  handshake, and the one of `get-roots-list`), `elicitation/create` (one and two rounds) and
  `sampling/createMessage`, with the notifications of each call (progress, the eight log levels, list changes).
- The first call of the session is a one-second `trigger-long-running-operation` (`$sequence`). The server's
  350 ms timer then fires inside that call on every run; without it the log message that follows the roots
  answer lands on a request boundary and is attributed to one request or the next by chance.
- Outside the harness, original and port side by side on the same messages, equal streams:
  subscribe / `trigger-resource-update` / unsubscribe (heard only while subscribed, only for that URI); a client
  without capabilities (tool list without the conditional tools, the tools' own refusals, log level filter,
  completions with context); elicitation declined, cancelled and accepted with content; a client with URL
  elicitation (`trigger-url-elicitation`, both paths, ids masked).
- The port loads no module of `@modelcontextprotocol/server`, `/core`, `/node`, `/server-legacy` or `/sdk` at run
  time (checked with a `node --import` preload that records every module loaded: 260 modules, none of the SDK).

Determinism shim, the same file on both sides: `node --import deterministic.mjs` (`original.json`,
`port.json`). It replaces `Math.random` by a fixed-seed generator and makes `Date.now()` / `new Date()`
answer one fixed instant (2026-01-02 15:04:05 UTC); `new Date(value)` and timers are untouched. Why:

- `toggle-simulated-logging` sends one of eight log messages picked with `Math.random`. Seven read
  `<Level>-level message`, one is spelled `Alert level-message` upstream. The two recorded runs drew two of
  the seven, so the recording excused `<anything> message` only, and a replay in which either server drew
  the odd one failed (2 of 21 runs; the original failed its own recording the same way). With the seed both
  servers draw the same message (`Math.random` is called once in the session, from `server/logging.js`, on
  both sides) and level and text are compared exactly.
- The dynamic resources (`get-resource-reference`, the dynamic text and blob resources, `resource-prompt`)
  print `new Date().toLocaleTimeString()`. Two runs seconds apart agree on ` AM` and on the length of the
  text (which decides the base64 padding of the blobs), so the recording made before noon UTC would have
  stopped matching after noon. With the fixed instant these nine answers are the same in every run and are
  compared exactly; no request of the session is marked unstable any more.

What the shim costs: nothing shows that two calls read the clock or draw separately; a server that called
`Math.random` a different number of times would show as a different log message; and the time printed is
always `3:04:05 PM`.

`gzip-file-as-resource` with its default URL answers `fetch failed` on both sides: the servers have no network
route in the empty environment. The hand-written calls use a `data:` URI and compress for real.

## What the binding needed

- Multi-round-trip tools (`bindings/node/sdk-mrtr.js`): see the filesystem port. Here they carry
  `roots/list`, `sampling/createMessage` and two rounds of `elicitation/create`.
- `fromJsonSchema` (`bindings/node/sdk-json-schema.js`): a JSON Schema as a tool's input and output schema,
  validated by a small validator of the common keywords, worded as the SDK's Ajv words a failure. A schema
  with a keyword it does not implement (`$ref`, `patternProperties`, `if`, ...) is refused when wrapped.
- `MissingRequiredClientCapabilityError`; `serverInfo.icons`; a raw shape `{}` as input schema.
- `createMessage` of 2.x returns the client's answer with its members in the SDK's order (the server prints
  it) instead of the engine's type.
- The server's own subscription handlers and `sendResourceUpdated`: see the memory port.

## Differences that remain

- `notifications/roots/list_changed` from the client does not make the port ask for the roots again (the
  engine consumes client notifications; a limit of the binding's SDK surface).
- `toggle-simulated-logging` and `toggle-subscriber-updates` start 5-second timers; only the first answer was
  compared, not the later ticks.

## Not ported

- `sse` and `streamableHttp` (`server/transports/*.js`): carried with their imports changed, but they build
  their own Express / `node:http` listeners around `createMcpHandler`, `toNodeHandler`, the legacy SSE transport
  and the SDK's bearer-auth helpers, which the binding does not have. Starting the port with either fails at
  import. Not replayed.
- The 2026-07-28 revision: the factory always gets `era: "legacy"`, so the tasks extension, events, webhooks
  and `simulate-research-query` (all 2026-only in this server) were not run.

## rules.json

Empty.
