"""Over stdio, handlers start in the order their requests were written."""
import json
import os
import subprocess
import sys
import unittest

CALLS, ROUNDS = 12, 10

SERVER = '''
import asyncio, json, sys, time
surface, mode = sys.argv[1:3]
options = {}
if surface == "plain":
    from tower_mcp import Server
    app = Server("order", "1.0")
    options = {"inline": True} if mode == "inline" else {}
elif surface == "fastmcp":
    from tower_mcp.fastmcp import FastMCP
    app = FastMCP("order")
else:
    from tower_mcp.mcpserver import MCPServer
    app = MCPServer("order")
started = []

if mode == "async":
    @app.tool(**options)
    async def mark(n: int) -> str:
        started.append(n)
        await asyncio.sleep(0.02)
        return json.dumps(started)
else:
    @app.tool(**options)
    def mark(n: int) -> str:
        started.append(n)
        time.sleep(0.002 if mode == "inline" else 0.02)
        return json.dumps(started)

app.run(transport="stdio")
'''


class StdioOrder(unittest.TestCase):
    def orders(self, surface, mode):
        """The order in which the calls of each pipelined batch started."""
        env = {**os.environ, "PYTHONPATH": os.pathsep.join(p for p in sys.path if p)}
        proc = subprocess.Popen([sys.executable, "-c", SERVER, surface, mode], stdin=subprocess.PIPE,
                                stdout=subprocess.PIPE, env=env)
        try:
            def send(*messages):
                proc.stdin.write("".join(json.dumps({"jsonrpc": "2.0", **m}) + "\n" for m in messages).encode())
                proc.stdin.flush()

            def answers(ids):
                got = {}
                while ids - got.keys():
                    line = proc.stdout.readline()
                    self.assertTrue(line, "the server closed stdout")
                    message = json.loads(line)
                    if message.get("id") in ids:
                        got[message["id"]] = message
                return got

            send({"id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}})
            answers({1})
            send({"method": "notifications/initialized"})
            for batch in range(ROUNDS):
                ids = range(100 + batch * CALLS, 100 + (batch + 1) * CALLS)
                send(*({"id": i, "method": "tools/call", "params": {"name": "mark", "arguments": {"n": i}}}
                       for i in ids))
                lists = [json.loads(m["result"]["content"][0]["text"]) for m in answers(set(ids)).values()]
                yield list(ids), max(lists, key=len)[batch * CALLS:]
        finally:
            proc.stdin.close()
            proc.stdout.close()
            proc.wait(10)

    def test_handlers_start_in_arrival_order(self):
        for surface, mode in (("plain", "sync"), ("plain", "async"), ("plain", "inline"),
                              ("fastmcp", "sync"), ("fastmcp", "async"),
                              ("mcpserver", "sync"), ("mcpserver", "async")):
            with self.subTest(surface=surface, mode=mode):
                for sent, started in self.orders(surface, mode):
                    self.assertEqual(started, sent)


if __name__ == "__main__":
    unittest.main()
