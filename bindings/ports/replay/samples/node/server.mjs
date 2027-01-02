// Sample ORIGINAL for the harness selftest: a small @modelcontextprotocol/sdk server (stdio).
import { McpServer, ResourceTemplate } from "@modelcontextprotocol/sdk/server/mcp.js";
import { completable } from "@modelcontextprotocol/sdk/server/completable.js";
import { StdioServerTransport } from "@modelcontextprotocol/sdk/server/stdio.js";
import { z } from "zod";

const server = new McpServer({ name: "replay-sample-ts-sdk", version: "1.0.0" });

server.registerTool(
  "add",
  { description: "Add two numbers.", inputSchema: { a: z.number(), b: z.number() } },
  async ({ a, b }) => ({ content: [{ type: "text", text: String(a + b) }] }),
);

server.registerTool(
  "greet",
  {
    description: "Greet someone, optionally with enthusiasm.",
    inputSchema: {
      name: z.string(),
      greeting: z.string().default("Hello"),
      excited: z.boolean().optional(),
    },
  },
  async ({ name, greeting, excited }) => ({
    content: [{ type: "text", text: `${greeting}, ${name}${excited ? "!" : "."}` }],
  }),
);

server.registerTool(
  "stats",
  {
    description: "Summarise a list of numbers.",
    inputSchema: { values: z.array(z.number()).min(1).describe("Numbers to summarise") },
    outputSchema: { count: z.number().int(), total: z.number(), mean: z.number() },
  },
  async ({ values }) => {
    const total = values.reduce((sum, v) => sum + v, 0);
    const out = { count: values.length, total, mean: total / values.length };
    return { content: [{ type: "text", text: JSON.stringify(out) }], structuredContent: out };
  },
);

server.registerTool(
  "fail",
  { description: "Always fails with the given reason.", inputSchema: { reason: z.string() } },
  async ({ reason }) => {
    throw new Error(`deliberate failure: ${reason}`);
  },
);

server.registerResource(
  "config",
  "config://app",
  { description: "Static application settings.", mimeType: "application/json" },
  async (uri) => ({
    contents: [{ uri: uri.href, mimeType: "application/json", text: JSON.stringify({ name: "replay-sample" }) }],
  }),
);

server.registerResource(
  "echo",
  new ResourceTemplate("echo://{text}", { list: undefined }),
  { description: "Echo the text in the URI." },
  async (uri, { text }) => ({ contents: [{ uri: uri.href, text: `echo: ${text}` }] }),
);

server.registerPrompt(
  "review",
  {
    description: "Ask for a code review.",
    argsSchema: {
      code: z.string(),
      language: completable(z.string(), (value) =>
        ["javascript", "typescript"].filter((name) => name.startsWith(value)),
      ),
      focus: z.string().optional(),
    },
  },
  ({ code, language, focus }) => ({
    messages: [{
      role: "user",
      content: { type: "text", text: `Please review this ${language} code for ${focus ?? "bugs"}:\n\n${code}` },
    }],
  }),
);

await server.connect(new StdioServerTransport());
