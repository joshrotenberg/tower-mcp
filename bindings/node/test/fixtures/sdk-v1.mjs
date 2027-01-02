// A server written for SDK 1.x `McpServer` (the older `tool()` / `resource()` / `prompt()` overloads and the
// `register*` methods), with only its imports changed. The same file was recorded against SDK 1.32.3 and
// replayed here with `replay.py check-port`; test/sdk.test.mjs pins what that showed.
import { McpServer, ResourceTemplate } from '@tower-mcp/server/sdk/server/mcp.js';
import { StdioServerTransport } from '@tower-mcp/server/sdk/server/stdio.js';
import { McpError, ErrorCode } from '@tower-mcp/server/sdk/types.js';
import { z } from "zod";

const server = new McpServer({ name: "probe-v1", version: "0.1.0", title: "Probe" }, { instructions: "probe", capabilities: { logging: {} } });

server.tool("zeta", async () => ({ content: [{ type: "text", text: "no args" }] }));
server.tool("alpha", "Described.", { q: z.string().min(1).describe("query"), n: z.number().int().optional() }, { readOnlyHint: true },
  async ({ q, n }) => ({ content: [{ type: "text", text: `${q}:${n}` }] }));
server.tool("mid", { when: z.enum(["now", "later"]).default("now"), tags: z.array(z.string()).optional() },
  async ({ when, tags }, extra) => ({ content: [{ type: "text", text: `${when}:${(tags || []).join()}:${typeof extra.signal}:${typeof extra.sendNotification}` }] }));
server.registerTool("obj", {
  title: "Object schema", description: "zod object", inputSchema: z.object({ s: z.string(), u: z.union([z.string(), z.number()]).optional(), d: z.record(z.string(), z.number()).optional() }),
  outputSchema: z.object({ ok: z.boolean(), n: z.number().int() }), annotations: { title: "Annot", destructiveHint: false }, _meta: { "x/y": 1 }
}, async ({ s }) => ({ content: [], structuredContent: { ok: true, n: s.length } }));
server.registerTool("badout", { outputSchema: { ok: z.boolean() } }, async () => ({ content: [], structuredContent: { ok: "no" } }));
server.registerTool("coded", { inputSchema: { c: z.number() } }, async ({ c }) => { throw new McpError(c, "coded failure", { c }); });
server.registerTool("iserr", {}, async () => ({ content: [{ type: "text", text: "bad" }], isError: true }));
server.registerTool("log", {}, async (extra) => {
  await server.sendLoggingMessage({ level: "info", data: "hello" });
  await extra.sendNotification({ method: "notifications/message", params: { level: "warning", data: { a: 1 } } });
  return { content: [{ type: "text", text: "logged" }] };
});

server.resource("readme", "file:///readme.md", async (uri) => ({ contents: [{ uri: uri.href, text: "read me" }] }));
server.resource("conf", "conf://app", { description: "Settings", mimeType: "application/json" }, async (uri) => ({ contents: [{ uri: uri.href, mimeType: "application/json", text: "{}" }] }));
server.resource("item", new ResourceTemplate("item://{kind}/{id}", {
  list: async () => ({ resources: [{ uri: "item://a/1", name: "a1" }, { uri: "item://b/2", name: "b2", description: "own" }] }),
  complete: { kind: (v) => ["apple", "avocado", "banana"].filter((k) => k.startsWith(v)) }
}), { description: "Items", mimeType: "text/plain" }, async (uri, { kind, id }) => ({ contents: [{ uri: uri.href, text: `${kind}/${id}` }] }));
server.registerResource("boom", "boom://x", { title: "Boom" }, async () => { throw new Error("read failed"); });

server.prompt("plain", async () => ({ messages: [{ role: "user", content: { type: "text", text: "plain" } }] }));
server.prompt("args", "With args.", { topic: z.string().describe("the topic"), tone: z.string().optional() },
  async ({ topic, tone }) => ({ description: "d", messages: [{ role: "user", content: { type: "text", text: `${topic}/${tone}` } }] }));
server.registerPrompt("reg", { title: "Registered", description: "registered", argsSchema: { x: z.string() } },
  ({ x }) => { if (x === "throw") throw new Error("prompt failed"); return { messages: [{ role: "assistant", content: { type: "text", text: x } }] }; });

await server.connect(new StdioServerTransport());
