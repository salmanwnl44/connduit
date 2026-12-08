// The services behind the explored gateway.
//
//   echo     http://127.0.0.1:6002   says what it received; also slow, stalled and streamed answers
//   reports  http://127.0.0.1:6003   a report takes 600 ms; the gateway lets two run at once
//   secure   https://localhost:6004  an https upstream with a certificate from the demo CA
//   pooled   http://127.0.0.1:6005   closes idle connections after 300 ms
//
// Nothing listens on 6999: that is the "retired" upstream.

import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import http from "node:http";
import https from "node:https";

const here = new URL(".", import.meta.url);
const read = (name) => readFileSync(new URL(name, here));

const REPORT_MS = 600;
const SLOW_START_MS = 5000;
const EVENT_GAP_MS = 150;
const DOWNLOAD_BYTES = 8 * 1024 * 1024;
const PIECE = Buffer.alloc(64 * 1024, "explorer-");

function json(response, status, value, headers = {}) {
  const body = Buffer.from(JSON.stringify(value));
  response.writeHead(status, { "content-type": "application/json", "content-length": body.length, ...headers });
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
    request.on("end", () => resolve({ bytes, sha256: hash.digest("hex") }));
    request.on("error", () => resolve({ bytes, sha256: "" }));
  });
}

async function echo(request, response) {
  const path = request.url.split("?")[0];

  if (path === "/api/slow-start") {
    const timer = setTimeout(() => json(response, 200, { late: true }), SLOW_START_MS);
    return response.on("close", () => clearTimeout(timer));
  }
  if (path === "/api/events" || path === "/api/stall") {
    // `stall` sends two events and then nothing more, ever.
    const total = path === "/api/stall" ? 2 : 5;
    response.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
    let sent = 0;
    const timer = setInterval(() => {
      sent += 1;
      response.write(`data: {"seq":${sent}}\n\n`);
      if (sent >= total) {
        clearInterval(timer);
        if (path === "/api/events") response.end();
      }
    }, EVENT_GAP_MS);
    return response.on("close", () => clearInterval(timer));
  }
  if (path === "/api/upload") {
    return json(response, 201, await drain(request));
  }
  if (path === "/api/download") {
    response.writeHead(200, { "content-type": "application/octet-stream", "content-length": DOWNLOAD_BYTES });
    let sent = 0;
    const write = () => {
      while (sent < DOWNLOAD_BYTES) {
        sent += PIECE.length;
        if (!response.write(PIECE)) return response.once("drain", write);
      }
      response.end();
    };
    return write();
  }
  if (path === "/api/hop") {
    return json(response, 200, { ok: true }, { "keep-alive": "timeout=5", "proxy-authenticate": "Basic", "x-backend": "echo" });
  }
  if (path === "/api/redirect") {
    response.writeHead(307, { location: "https://elsewhere.example/next", "content-length": 0 });
    return response.end();
  }
  if (path === "/api/teapot") return json(response, 418, { error: "the backend's own error" });

  const body = await drain(request);
  json(response, 200, { service: "echo", method: request.method, url: request.url, headers: request.headers, body });
}

let reportsRunning = 0;
let reportsPeak = 0;
function reports(request, response) {
  if (request.url === "/reports/_peak") {
    const peak = reportsPeak;
    reportsPeak = 0;
    return json(response, 200, { peak });
  }
  reportsRunning += 1;
  reportsPeak = Math.max(reportsPeak, reportsRunning);
  const timer = setTimeout(() => {
    reportsRunning -= 1;
    json(response, 200, { report: "ready" });
  }, REPORT_MS);
  response.on("close", () => {
    if (!response.writableEnded) {
      clearTimeout(timer);
      reportsRunning -= 1;
    }
  });
}

function secure(request, response) {
  json(response, 200, { service: "secure", url: request.url, host: request.headers.host });
}

function pooled(request, response) {
  json(response, 200, { service: "pooled" });
}

const guard = (service) => (request, response) => {
  Promise.resolve(service(request, response)).catch((error) => {
    if (!response.headersSent) json(response, 500, { error: String(error) });
  });
};

/** Starts every backend. Resolves once all of them listen. */
export async function startBackends() {
  const servers = [
    [http.createServer(guard(echo)), 6002],
    [http.createServer(guard(reports)), 6003],
    [https.createServer({ key: read("certs/secure.key"), cert: read("certs/secure.pem") }, guard(secure)), 6004],
    [http.createServer(guard(pooled)), 6005],
  ];
  servers[3][0].keepAliveTimeout = 300;
  await Promise.all(
    servers.map(
      ([server, port]) =>
        new Promise((resolve, reject) => {
          server.once("error", reject);
          server.listen(port, "127.0.0.1", resolve);
        }),
    ),
  );
  return {
    /** The reports service's peak concurrency since the last call. */
    reportsPeak: () => {
      const peak = reportsPeak;
      reportsPeak = 0;
      return peak;
    },
    stop: () => {
      for (const [server] of servers) {
        server.closeAllConnections?.();
        server.close();
      }
    },
  };
}
