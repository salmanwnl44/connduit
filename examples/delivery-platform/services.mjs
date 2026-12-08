// The backend services of a food-delivery platform, as stand-ins.
//
//   node services.mjs            all services except `kitchen`
//   node services.mjs kitchen    only `kitchen`, so the lab can kill and restart it
//
//   api       http://127.0.0.1:5001   menus, orders: the bulk of the traffic
//   pricing   http://127.0.0.1:5002   a quote takes 150 ms; few can run at once
//   tracking  http://127.0.0.1:5003   courier positions as a server-sent event stream
//   media     http://127.0.0.1:5004   photo and receipt uploads and downloads
//   partner   https://localhost:5005  a restaurant partner API, private-CA TLS
//   kitchen   http://127.0.0.1:5006   order status; the service that gets restarted
//   legacy    http://127.0.0.1:5007   closes idle connections after 200 ms
//
// They run in their own process so the load generator does not share an event
// loop with the services it measures. No dependencies.

import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import http from "node:http";
import https from "node:https";

const here = new URL(".", import.meta.url);
const read = (name) => readFileSync(new URL(name, here));

const QUOTE_MS = 150;
const EVENT_GAP_MS = 100;
const MIB = 1024 * 1024;
/** Download sizes a client may ask for, by name. */
const DOWNLOADS = new Map([
  ["small", 64 * 1024],
  ["photo", 2 * MIB],
  ["video", 48 * MIB],
]);
/** How many events a tracking stream sends, by name. */
const STREAMS = new Map([
  ["short", 10],
  ["trip", 40],
]);

const MENU = Buffer.from(
  JSON.stringify({
    restaurants: Array.from({ length: 24 }, (_, index) => ({
      id: `r-${index}`,
      name: `Restaurant ${index}`,
      cuisine: ["thai", "pizza", "sushi", "tacos"][index % 4],
      rating: 3.5 + (index % 15) / 10,
      eta_minutes: 15 + (index % 30),
    })),
  }),
);
const CHUNK = Buffer.alloc(64 * 1024, "delivery-platform-");

function json(response, status, value, headers = {}) {
  const body = Buffer.isBuffer(value) ? value : Buffer.from(JSON.stringify(value));
  response.writeHead(status, {
    "content-type": "application/json",
    "content-length": body.length,
    ...headers,
  });
  response.end(body);
}

function drain(request) {
  return new Promise((resolve) => {
    let bytes = 0;
    const hash = createHash("sha256");
    request.on("data", (chunk) => {
      bytes += chunk.length;
      hash.update(chunk);
    });
    request.on("end", () => resolve({ bytes, sha256: hash.digest("hex"), complete: true }));
    request.on("error", () => resolve({ bytes, sha256: "", complete: false }));
    request.on("aborted", () => resolve({ bytes, sha256: "", complete: false }));
  });
}

// --- api -------------------------------------------------------------------

let nextOrder = 1;

async function api(request, response) {
  const url = new URL(request.url, "http://api");

  if (url.pathname === "/v1/restaurants") return json(response, 200, MENU);

  // What the service received: the lab reads it to check the header policy.
  if (url.pathname === "/v1/_received") {
    const body = await drain(request);
    return json(response, 200, {
      method: request.method,
      url: request.url,
      httpVersion: request.httpVersion,
      headers: request.headers,
      rawHeaders: request.rawHeaders,
      trailers: request.trailers,
      body,
    });
  }

  if (url.pathname === "/v1/orders" && request.method === "POST") {
    const body = await drain(request);
    const id = nextOrder++;
    return json(response, 201, { id, bytes: body.bytes }, { location: `/v1/orders/${id}` });
  }

  if (/^\/v1\/orders\/\d+$/.test(url.pathname)) {
    if (request.method === "DELETE") {
      response.writeHead(204);
      return response.end();
    }
    return json(response, 200, { id: url.pathname.slice(11), status: "on its way" });
  }

  if (url.pathname === "/v1/_status/503") return json(response, 503, { error: "overloaded" });
  if (url.pathname === "/v1/_status/500") return json(response, 500, { error: "broken" });
  if (url.pathname === "/v1/_redirect") {
    response.writeHead(307, { location: "https://elsewhere.example/v1/orders", "content-length": 0 });
    return response.end();
  }
  // A response with hop-by-hop headers the gateway must not relay.
  if (url.pathname === "/v1/_hop") {
    return json(response, 200, { ok: true }, {
      "keep-alive": "timeout=5",
      "proxy-authenticate": "Basic",
      "x-backend": "api",
    });
  }
  // The connection is cut before any response.
  if (url.pathname === "/v1/_reset") return request.socket.destroy();

  json(response, 404, { error: "not found at api", path: url.pathname });
}

// --- pricing ---------------------------------------------------------------

let quoting = 0;
let quotingPeak = 0;

function pricing(request, response) {
  const url = new URL(request.url, "http://pricing");
  if (url.pathname === "/quote/_peak") {
    const peak = quotingPeak;
    quotingPeak = 0;
    return json(response, 200, { peak });
  }
  if (url.pathname.startsWith("/quote")) {
    quoting += 1;
    quotingPeak = Math.max(quotingPeak, quoting);
    const timer = setTimeout(() => {
      quoting -= 1;
      json(response, 200, { fee: 3.5, surge: 1.2 });
    }, QUOTE_MS);
    return response.on("close", () => {
      if (!response.writableEnded) {
        clearTimeout(timer);
        quoting -= 1;
      }
    });
  }
  json(response, 404, { error: "not found at pricing" });
}

// --- tracking --------------------------------------------------------------

let streamsOpen = 0;

function tracking(request, response) {
  const url = new URL(request.url, "http://tracking");
  if (url.pathname === "/_open") return json(response, 200, { open: streamsOpen });

  const events = STREAMS.get(url.pathname.split("/").pop());
  if (events === undefined) return json(response, 404, { error: "not found at tracking" });

  response.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
  streamsOpen += 1;
  let sent = 0;
  const timer = setInterval(() => {
    sent += 1;
    response.write(`data: {"lat":${52 + sent / 1000},"lon":13.4,"seq":${sent}}\n\n`);
    if (sent >= events) {
      clearInterval(timer);
      response.end("event: done\ndata: {}\n\n");
    }
  }, EVENT_GAP_MS);
  response.on("close", () => {
    clearInterval(timer);
    streamsOpen -= 1;
  });
}

// --- media -----------------------------------------------------------------

async function media(request, response) {
  const url = new URL(request.url, "http://media");

  if (request.method === "POST" || request.method === "PUT") {
    const body = await drain(request);
    if (!body.complete) return response.destroy();
    return json(response, 201, {
      ...body,
      contentLength: request.headers["content-length"] ?? null,
      transferEncoding: request.headers["transfer-encoding"] ?? null,
    });
  }

  const size = DOWNLOADS.get(url.pathname.split("/").pop());
  if (size === undefined) return json(response, 404, { error: "not found at media" });

  // `?chunked` leaves out the length, so the body is chunk-encoded.
  const headers = { "content-type": "application/octet-stream" };
  if (!url.searchParams.has("chunked")) headers["content-length"] = size;
  response.writeHead(200, headers);
  if (request.method === "HEAD") return response.end();

  let sent = 0;
  const write = () => {
    while (sent < size) {
      const piece = sent + CHUNK.length > size ? CHUNK.subarray(0, size - sent) : CHUNK;
      sent += piece.length;
      if (!response.write(piece)) return response.once("drain", write);
    }
    response.end();
  };
  write();
}

// --- partner, kitchen, legacy ----------------------------------------------

function partner(request, response) {
  json(response, 200, { partners: ["north", "south"], path: request.url, host: request.headers.host });
}

function kitchen(request, response) {
  json(response, 200, { status: "cooking", pid: process.pid });
}

function legacy(request, response) {
  json(response, 200, { legacy: true });
}

// --- start -----------------------------------------------------------------

function guard(service) {
  return (request, response) => {
    Promise.resolve(service(request, response)).catch((error) => {
      if (!response.headersSent) json(response, 500, { error: String(error) });
    });
  };
}

const only = process.argv[2];
const servers =
  only === "kitchen"
    ? [[http.createServer(guard(kitchen)), 5006, "kitchen"]]
    : [
        [http.createServer(guard(api)), 5001, "api"],
        [http.createServer(guard(pricing)), 5002, "pricing"],
        [http.createServer(guard(tracking)), 5003, "tracking"],
        [http.createServer(guard(media)), 5004, "media"],
        [
          https.createServer(
            { key: read("certs/partner.key"), cert: read("certs/partner.pem") },
            guard(partner),
          ),
          5005,
          "partner",
        ],
        [http.createServer(guard(legacy)), 5007, "legacy"],
      ];

for (const [server, , name] of servers) {
  // Long keep-alive: under load a backend should not be the one closing
  // connections. `legacy` is the exception, on purpose.
  server.keepAliveTimeout = name === "legacy" ? 200 : 120000;
  server.headersTimeout = 125000;
  server.requestTimeout = 0;
}

await Promise.all(
  servers.map(
    ([server, port]) =>
      new Promise((resolve, reject) => {
        server.once("error", reject);
        server.listen(port, "127.0.0.1", resolve);
      }),
  ),
);
console.log(`ready ${servers.map(([, port, name]) => `${name}:${port}`).join(" ")}`);

const stop = () => process.exit(0);
process.on("SIGTERM", stop);
process.on("SIGINT", stop);
