// A deliberately boring HTTP backend for the throughput harness.
//
//   node backend.mjs --port 18001 [--port 18003] [--name a] [--body 64]
//
// Every request gets the same small response, so the only work in the
// measurement that is not the gateway's is the load generator's and this
// server's. `x-backend` names the listener as `<name>-<port>`, which is how
// the harness sees which target a request reached.
//
// `--port` may be repeated. Two ports in one process is how the harness
// measures what rotating between two targets costs the gateway without also
// handing the backend a second process's worth of CPU: the targets differ, the
// server behind them does not.
//
// Keep-alive is held open far longer than any measurement window: a backend
// that closes pooled connections would put connection setup into the numbers.

import http from "node:http";

const args = process.argv.slice(2);
const option = (name, fallback) => {
  const index = args.indexOf(`--${name}`);
  return index === -1 ? fallback : args[index + 1];
};

const ports = args.flatMap((arg, index) => (arg === "--port" ? [Number(args[index + 1])] : []));
if (ports.length === 0) ports.push(18001);
const name = option("name", String(ports[0]));
const bytes = Number(option("body", "64"));

for (const port of ports) {
  if (!Number.isInteger(port) || port <= 0 || port > 65535) {
    console.error(`backend: --port must be a port number, got ${port}`);
    process.exit(2);
  }
}

// A JSON body of exactly `bytes` bytes (nine of them are `{"ok":""}`), so the
// response size is a parameter rather than an accident of what this file
// happens to say.
const overhead = '{"ok":""}'.length;
const filler = "x".repeat(Math.max(0, bytes - overhead));
const body = Buffer.from(`{"ok":"${filler}"}`);

const servers = ports.map((port) => {
  const headers = {
    "content-type": "application/json",
    "content-length": String(body.length),
    "x-backend": `${name}-${port}`,
  };
  const server = http.createServer((request, response) => {
    // Drain any body: an undrained request body stalls keep-alive.
    request.resume();
    response.writeHead(200, headers);
    response.end(body);
  });
  // Far longer than any measurement window: a backend that closed pooled
  // connections would put connection setup into the numbers.
  server.keepAliveTimeout = 120_000;
  server.headersTimeout = 125_000;
  server.maxRequestsPerSocket = 0;
  server.on("connection", (socket) => socket.setNoDelay(true));
  server.listen(port, "127.0.0.1", () => {
    console.log(`backend ${name} listening on 127.0.0.1:${port} (${body.length} byte body)`);
  });
  return server;
});

const stop = () => {
  for (const server of servers) server.close();
  process.exit(0);
};
process.on("SIGINT", stop);
process.on("SIGTERM", stop);
