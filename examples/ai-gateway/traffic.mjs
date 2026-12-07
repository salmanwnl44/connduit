// The calls an application makes through the gateway, including the ones
// that go wrong. Each scenario exercises one thing the gateway does.
//
// Used by dashboard.mjs (the "Send demo traffic" button) and by check.mjs.

import { randomBytes } from "node:crypto";
import { readFileSync } from "node:fs";
import https from "node:https";
import tls from "node:tls";

const here = new URL(".", import.meta.url);

export const EDGE = { host: "localhost", port: 8444 };

/**
 * The API key the demo applications send. It is made up when the process
 * starts and means nothing to anyone; the dashboard uses it to show that a
 * credential crosses the gateway without being written to the log.
 */
export const DEMO_KEY = `demo-${randomBytes(12).toString("hex")}`;

/** The address a client pretends to come from, to show it is not believed. */
export const SPOOFED_ADDRESS = "203.0.113.9";
export const SPOOFED_REQUEST_ID = "chosen-by-the-client";

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

let cachedCa;
function ca() {
  cachedCa ??= readFileSync(new URL("certs/ca.pem", here));
  return cachedCa;
}

/**
 * One HTTPS call through the gateway. Never rejects: a broken connection is a
 * result (`error`), because several scenarios expect one.
 */
export function call(method, path, { body, headers = {}, demoCase = "" } = {}) {
  return new Promise((resolve) => {
    const started = Date.now();
    const payload =
      body === undefined ? undefined : Buffer.isBuffer(body) ? body : Buffer.from(JSON.stringify(body));
    const result = { status: 0, headers: {}, text: "", chunks: 0, firstByteMs: null, totalMs: 0 };
    const finish = (extra = {}) => resolve({ ...result, ...extra, totalMs: Date.now() - started });

    const request = https.request(
      {
        ...EDGE,
        method,
        path,
        ca: ca(),
        agent: false,
        headers: {
          authorization: `Bearer ${DEMO_KEY}`,
          ...(payload === undefined
            ? {}
            : { "content-type": "application/json", "content-length": payload.length }),
          ...(demoCase === "" ? {} : { "x-demo-case": demoCase }),
          ...headers,
        },
      },
      (response) => {
        result.status = response.statusCode;
        result.headers = response.headers;
        response.on("data", (chunk) => {
          result.firstByteMs ??= Date.now() - started;
          result.chunks += 1;
          if (result.text.length < 4096) result.text += chunk.toString();
        });
        response.on("end", () => finish());
        response.on("error", (error) => finish({ error: error.code ?? String(error) }));
        response.on("aborted", () => finish({ error: "aborted" }));
      },
    );
    // Once a response has started, a write error is the gateway closing an
    // upload it has already refused; the response is the result.
    request.on("error", (error) => {
      if (result.status === 0) finish({ error: error.code ?? String(error) });
    });
    request.end(payload);
  });
}

/** Raw bytes over TLS, for requests no HTTP client would send. */
function raw(text) {
  return new Promise((resolve) => {
    let received = "";
    const socket = tls.connect({ ...EDGE, ca: ca(), servername: "localhost" }, () => socket.write(text));
    socket.on("data", (chunk) => (received += chunk.toString()));
    socket.on("close", () => resolve(received));
    socket.on("error", () => resolve(received));
    socket.setTimeout(3000, () => socket.destroy());
  });
}

const chat = (model, extra = {}) => ({
  model,
  messages: [{ role: "user", content: "What does a gateway do?" }],
  ...extra,
});

/**
 * Runs every scenario once and returns what the client saw, by scenario name.
 */
export async function runTraffic() {
  const seen = {};

  // Ordinary calls to each provider.
  seen.models = await call("GET", "/v1/models");
  seen.chat = await call("POST", "/v1/chat/completions", { body: chat("demo-fast") });
  seen.chatStream = await call("POST", "/v1/chat/completions", {
    body: chat("demo-fast", { stream: true }),
  });
  seen.messages = await call("POST", "/v1/messages", {
    body: { model: "demo-fast", max_tokens: 64, messages: [{ role: "user", content: "Hello" }] },
  });
  seen.embeddings = await call("POST", "/v1/embeddings", {
    body: { model: "demo-fast", input: ["gateway", "proxy"] },
  });

  // A client that lies about where it comes from and which request this is.
  seen.spoof = await call("POST", "/v1/chat/completions", {
    body: chat("demo-fast"),
    demoCase: "spoof",
    headers: { "x-forwarded-for": SPOOFED_ADDRESS, "x-request-id": SPOOFED_REQUEST_ID },
  });

  // The provider's own errors reach the application unchanged.
  seen.rateLimited = await call("POST", "/v1/chat/completions", { body: chat("demo-rate-limited") });

  // Routing: unknown path, wrong method, a request without a Host header.
  seen.unknown = await call("POST", "/v1/images/generations", { body: {} });
  seen.wrongMethod = await call("GET", "/v1/chat/completions");
  seen.noHost = await raw("GET /v1/models HTTP/1.1\r\nConnection: close\r\n\r\n");

  // A prompt larger than `max_request_body`.
  seen.tooLarge = await call("POST", "/v1/chat/completions", {
    body: chat("demo-fast", { attachment: "x".repeat(300 * 1024) }),
  });

  // Four generations at once on a model with two slots.
  seen.local = await Promise.all(
    [1, 2, 3, 4].map(() => call("POST", "/local/v1/chat/completions", { body: chat("demo-fast") })),
  );

  // Providers that misbehave: slow to start, silent mid-stream, unverifiable,
  // and gone.
  [seen.slowStart, seen.stall, seen.unverified, seen.retired] = await Promise.all([
    call("POST", "/v1/chat/completions", { body: chat("demo-slow-start") }),
    call("POST", "/v1/chat/completions", { body: chat("demo-stall", { stream: true }) }),
    call("POST", "/unverified/v1/messages", { body: chat("demo-fast") }),
    call("POST", "/retired/v1/chat/completions", { body: chat("demo-fast") }),
  ]);

  // The chat provider closes idle connections after 300 ms. The next
  // idempotent call may find the pooled connection dead; the gateway retries
  // it once on a fresh one.
  await sleep(600);
  seen.afterIdle = await call("GET", "/v1/models");

  return seen;
}
