// The storefront's backend services, in one process for the demo.
//
//   users    http://127.0.0.1:3001   JSON CRUD, plus /_debug/request
//   catalog  https://localhost:3002  private-CA TLS; streaming and slow paths
//   uploads  http://127.0.0.1:3003   accepts request bodies
//   web      http://127.0.0.1:3004   the static site
//
// No dependencies: Node's standard library only.

import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import http from "node:http";
import https from "node:https";
import { gzipSync } from "node:zlib";

const here = new URL(".", import.meta.url);
const read = (name) => readFileSync(new URL(name, here));

function json(response, status, value, headers = {}) {
  const body = Buffer.from(JSON.stringify(value));
  response.writeHead(status, {
    "content-type": "application/json",
    "content-length": body.length,
    ...headers,
  });
  response.end(body);
}

/**
 * The delays a caller may ask for, in milliseconds. The query string picks one
 * by its value; it never supplies a duration of its own, so a caller cannot
 * hold a timer open for as long as it likes.
 */
const DELAYS = [10, 500, 800, 1500, 4000];
function delayFrom(url, fallback) {
  const requested = Number(url.searchParams.get("ms"));
  return DELAYS.find((allowed) => allowed === requested) ?? fallback;
}

function collect(request) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", () => resolve(Buffer.concat(chunks)));
    request.on("error", reject);
  });
}

// --- users ---------------------------------------------------------------

const users = new Map([
  ["1", { id: "1", name: "Ada" }],
  ["2", { id: "2", name: "Grace" }],
]);
let nextUser = 3;

async function usersService(request, response) {
  const url = new URL(request.url, "http://users");

  // What the service actually received: the demo uses it to show the
  // gateway's header policy.
  if (url.pathname === "/api/users/_debug/request") {
    const body = await collect(request);
    return json(response, 200, {
      method: request.method,
      url: request.url,
      httpVersion: request.httpVersion,
      headers: request.headers,
      rawHeaders: request.rawHeaders,
      bodyLength: body.length,
    });
  }

  // Holds the response, so the demo can show capacity limits and drain.
  if (url.pathname === "/api/reports/slow") {
    const wait = delayFrom(url, 500);
    return setTimeout(() => json(response, 200, { report: "done", wait }), wait);
  }

  if (url.pathname === "/api/users/_fail") {
    return json(response, 500, { error: "the users service failed" });
  }

  if (url.pathname === "/api/users/_cookies") {
    response.writeHead(204, { "set-cookie": ["a=1; Path=/", "b=2; Path=/"] });
    return response.end();
  }

  if (url.pathname === "/api/users") {
    if (request.method === "GET" || request.method === "HEAD") {
      return json(response, 200, [...users.values()]);
    }
    if (request.method === "POST") {
      const body = JSON.parse((await collect(request)).toString() || "{}");
      const id = String(nextUser++);
      users.set(id, { id, name: body.name });
      return json(response, 201, users.get(id), { location: `/api/users/${id}` });
    }
  }

  const id = url.pathname.match(/^\/api\/users\/([^/]+)$/)?.[1];
  if (id !== undefined) {
    if (!users.has(id)) return json(response, 404, { error: "no such user" });
    if (request.method === "GET") return json(response, 200, users.get(id));
    if (request.method === "PUT") {
      const body = JSON.parse((await collect(request)).toString() || "{}");
      users.set(id, { id, name: body.name });
      return json(response, 200, users.get(id));
    }
    if (request.method === "DELETE") {
      users.delete(id);
      response.writeHead(204);
      return response.end();
    }
  }

  json(response, 404, { error: "not found in users", path: url.pathname });
}

// --- catalog -------------------------------------------------------------

export const EXPORT_BYTES = 5 * 1024 * 1024;
const exportChunk = Buffer.alloc(64 * 1024, "catalog-export-");

function catalogService(request, response) {
  const url = new URL(request.url, "https://catalog");

  if (url.pathname === "/" || url.pathname === "/items") {
    return json(response, 200, {
      path: request.url,
      items: [{ sku: "A-1", name: "Kettle" }, { sku: "B-2", name: "Teapot" }],
    });
  }

  // A large chunked response: no Content-Length, written in pieces.
  if (url.pathname === "/export") {
    response.writeHead(200, { "content-type": "application/octet-stream" });
    let sent = 0;
    const write = () => {
      while (sent < EXPORT_BYTES) {
        sent += exportChunk.length;
        if (!response.write(exportChunk)) return response.once("drain", write);
      }
      response.end();
    };
    return write();
  }

  // Headers arrive late: longer than `upstream_ttfb` is a 504.
  if (url.pathname === "/slow") {
    const wait = delayFrom(url, 1000);
    return setTimeout(() => json(response, 200, { waited: wait }), wait);
  }

  // Headers and a few bytes, then silence: `read_idle` must cut it.
  if (url.pathname === "/stall") {
    response.writeHead(200, { "content-type": "text/plain" });
    return response.write("first bytes, then nothing\n");
  }

  // Promises 1000 bytes, sends 10, and drops the connection.
  if (url.pathname === "/truncated") {
    response.writeHead(200, { "content-length": 1000 });
    response.write("0123456789");
    return setTimeout(() => request.socket.destroy(), 100);
  }

  json(response, 404, { error: "not found in catalog", path: url.pathname });
}

// --- uploads -------------------------------------------------------------

function uploadsService(request, response) {
  const hash = createHash("sha256");
  let bytes = 0;
  request.on("data", (chunk) => {
    bytes += chunk.length;
    hash.update(chunk);
  });
  request.on("end", () =>
    json(response, 201, {
      bytes,
      sha256: hash.digest("hex"),
      contentLength: request.headers["content-length"] ?? null,
      transferEncoding: request.headers["transfer-encoding"] ?? null,
    }),
  );
  request.on("error", () => {});
}

// --- web -----------------------------------------------------------------

const index = "<!doctype html><title>Storefront</title><h1>Storefront</h1>\n";
const script = 'console.log("storefront");\n'.repeat(200);

function webService(request, response) {
  const url = new URL(request.url, "http://web");

  if (url.pathname === "/") {
    response.writeHead(200, {
      "content-type": "text/html",
      "content-length": Buffer.byteLength(index),
      "cache-control": "no-cache",
    });
    return response.end(request.method === "HEAD" ? undefined : index);
  }

  // Pre-compressed: the gateway must relay the bytes and the encoding as is.
  if (url.pathname === "/assets/app.js") {
    const body = gzipSync(script);
    response.writeHead(200, {
      "content-type": "text/javascript",
      "content-encoding": "gzip",
      "content-length": body.length,
      etag: '"app-1"',
    });
    return response.end(body);
  }

  // A redirect is a response for the browser, not for the gateway to follow.
  if (url.pathname === "/assets/old.js") {
    response.writeHead(302, { location: "/assets/app.js", "content-length": 0 });
    return response.end();
  }

  json(response, 404, { error: "not found in web", path: url.pathname });
}

// --- start ---------------------------------------------------------------

function guard(service) {
  return (request, response) => {
    Promise.resolve(service(request, response)).catch((error) => {
      if (!response.headersSent) json(response, 500, { error: String(error) });
    });
  };
}

export function startServices() {
  const servers = [
    [http.createServer(guard(usersService)), 3001, "users"],
    [
      https.createServer(
        { key: read("certs/catalog.key"), cert: read("certs/catalog.pem") },
        guard(catalogService),
      ),
      3002,
      "catalog",
    ],
    [http.createServer(guard(uploadsService)), 3003, "uploads"],
    [http.createServer(guard(webService)), 3004, "web"],
  ];

  // The users service drops idle connections quickly. The gateway keeps a
  // connection pool, so this is how a pooled connection goes stale.
  servers[0][0].keepAliveTimeout = 300;

  const listening = servers.map(
    ([server, port, name]) =>
      new Promise((resolve, reject) => {
        server.once("error", reject);
        server.listen(port, "127.0.0.1", () => resolve({ server, port, name }));
      }),
  );

  return Promise.all(listening).then((started) => ({
    started,
    stop: () =>
      Promise.all(
        started.map(
          ({ server }) =>
            new Promise((resolve) => {
              server.closeAllConnections?.();
              server.close(() => resolve());
            }),
        ),
      ),
  }));
}

// Started directly (`node services.mjs`), not imported by check.mjs.
if (process.argv[1]?.endsWith("services.mjs")) {
  const { started } = await startServices();
  for (const { name, port } of started) console.log(`${name} listening on 127.0.0.1:${port}`);
}
