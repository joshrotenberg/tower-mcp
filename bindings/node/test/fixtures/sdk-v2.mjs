// A server written for SDK 2.x (`@modelcontextprotocol/server` 2.6.0), with only its imports changed.
import { McpServer, ResourceTemplate, ProtocolError, ProtocolErrorCode, completable } from '@tower-mcp/server/v2';
import { StdioServerTransport } from '@tower-mcp/server/v2/stdio';
import { z } from "zod";

const server = new McpServer({ name: "probe-v2", version: "0.2.0" }, { instructions: "v2 probe", capabilities: { logging: {} } });

server.registerTool("zeta", { description: "No arguments." }, async () => ({ content: [{ type: "text", text: "none" }] }));
server.registerTool("alpha", {
  title: "Alpha", description: "Object schema.",
  inputSchema: z.object({ q: z.string().min(1).describe("query"), n: z.number().int().optional(), mode: z.enum(["a", "b"]).default("a") }),
  annotations: { readOnlyHint: true }, _meta: { k: "v" }
}, async ({ q, n, mode }, ctx) => ({ content: [{ type: "text", text: `${q}:${n}:${mode}:${typeof ctx.mcpReq.id}:${typeof ctx.mcpReq.signal}` }] }));
server.registerTool("out", {
  inputSchema: z.object({ s: z.string() }), outputSchema: z.object({ len: z.number() })
}, async ({ s }) => ({ structuredContent: { len: s.length } }));
server.registerTool("badout", { outputSchema: z.object({ ok: z.boolean() }) }, async () => ({ content: [], structuredContent: { ok: "no" } }));
server.registerTool("coded", { inputSchema: z.object({ c: z.number() }) }, async ({ c }) => { throw new ProtocolError(c, "coded failure", { c }); });
server.registerTool("log", {}, async (ctx) => { await ctx.mcpReq.log("info", "hello"); return { content: [{ type: "text", text: "logged" }] }; });

server.registerResource("conf", "conf://app", { description: "Settings", mimeType: "application/json" }, async (uri) => ({ contents: [{ uri: uri.href, mimeType: "application/json", text: "{}" }] }));
server.registerResource("item", new ResourceTemplate("item://{kind}/{id}", {
  list: async () => ({ resources: [{ uri: "item://a/1", name: "a1" }] }),
  complete: { kind: (v) => ["apple", "avocado", "banana"].filter((k) => k.startsWith(v)) }
}), { title: "Items", description: "Items" }, async (uri, { kind, id }) => ({ contents: [{ uri: uri.href, text: `${kind}/${id}` }] }));

server.registerPrompt("plain", { description: "plain" }, async () => ({ messages: [{ role: "user", content: { type: "text", text: "plain" } }] }));
server.registerPrompt("args", { title: "Args", argsSchema: z.object({
  topic: z.string().describe("the topic"), lang: completable(z.string(), (v) => ["js", "json", "ts"].filter((k) => k.startsWith(v))), tone: z.string().optional() }) },
  async ({ topic, lang, tone }) => ({ messages: [{ role: "user", content: { type: "text", text: `${topic}/${lang}/${tone}` } }] }));

await server.connect(new StdioServerTransport());
