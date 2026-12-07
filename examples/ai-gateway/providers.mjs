// Stand-ins for the model providers an AI gateway sits in front of.
//
//   chat        http://127.0.0.1:4001   POST /v1/chat/completions (JSON or SSE), GET /v1/models
//   messages    https://localhost:4002  POST /v1/messages (SSE), private-CA TLS
//   embeddings  http://127.0.0.1:4003   POST /v1/embeddings
//   local       http://127.0.0.1:4004   POST /v1/chat/completions, slow: a GPU with two slots
//
// They answer in the shape of the common chat, messages, and embeddings APIs,
// with canned text. No model runs and nothing leaves the machine.
//
// The `model` field of a request picks the behaviour, so every failure the
// gateway handles can be produced on demand:
//
//   demo-fast          answers at once
//   demo-slow-start    sends nothing for 4 s (longer than `upstream_ttfb`)
//   demo-stall         streams three tokens, then goes silent (`read_idle`)
//   demo-rate-limited  answers 429 with Retry-After
//
// No dependencies: Node's standard library only.

import { readFileSync } from "node:fs";
import http from "node:http";
import https from "node:https";

const here = new URL(".", import.meta.url);
const read = (name) => readFileSync(new URL(name, here));

const TOKENS = "A gateway routes each request to the provider that serves it .".split(" ");
const TOKEN_GAP_MS = 40;
const SLOW_START_MS = 4000;
const GPU_MS = 700;

const BEHAVIOURS = new Set(["demo-fast", "demo-slow-start", "demo-stall", "demo-rate-limited"]);

function json(response, status, value, headers = {}) {
  const body = Buffer.from(JSON.stringify(value));
  response.writeHead(status, {
    "content-type": "application/json",
    "content-length": body.length,
    ...headers,
  });
  response.end(body);
}

function collect(request) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", () => resolve(Buffer.concat(chunks)));
    request.on("error", reject);
  });
}

async function readJson(request) {
  try {
    const value = JSON.parse((await collect(request)).toString() || "{}");
    return value !== null && typeof value === "object" ? value : {};
  } catch {
    return {};
  }
}

/** The behaviour a request asked for; anything unknown is the fast one. */
function behaviourOf(body) {
  return BEHAVIOURS.has(body.model) ? body.model : "demo-fast";
}

/** Server-sent events, one token at a time, the way a model streams. */
function streamTokens(response, frame, { stopAfter = TOKENS.length } = {}) {
  response.writeHead(200, {
    "content-type": "text/event-stream",
    "cache-control": "no-cache",
  });
  let sent = 0;
  const timer = setInterval(() => {
    if (sent >= stopAfter) {
      clearInterval(timer);
      // A stalled stream stays open and silent; a finished one ends.
      if (stopAfter === TOKENS.length) response.end("data: [DONE]\n\n");
      return;
    }
    response.write(`data: ${JSON.stringify(frame(TOKENS[sent]))}\n\n`);
    sent += 1;
  }, TOKEN_GAP_MS);
  response.on("close", () => clearInterval(timer));
}

function completion(text) {
  return {
    object: "chat.completion",
    model: "demo-fast",
    choices: [{ index: 0, message: { role: "assistant", content: text }, finish_reason: "stop" }],
    usage: { prompt_tokens: 12, completion_tokens: TOKENS.length, total_tokens: 12 + TOKENS.length },
  };
}

// --- chat ------------------------------------------------------------------

async function chatService(request, response) {
  const url = new URL(request.url, "http://chat");

  if (request.method === "GET" && url.pathname === "/v1/models") {
    return json(response, 200, {
      object: "list",
      data: [...BEHAVIOURS].map((id) => ({ id, object: "model" })),
    });
  }

  if (request.method === "POST" && url.pathname === "/v1/chat/completions") {
    const body = await readJson(request);
    const behaviour = behaviourOf(body);

    if (behaviour === "demo-rate-limited") {
      return json(
        response,
        429,
        { error: { type: "rate_limit_error", message: "slow down" } },
        { "retry-after": "2" },
      );
    }
    if (behaviour === "demo-slow-start") {
      const timer = setTimeout(() => json(response, 200, completion("too late")), SLOW_START_MS);
      return response.on("close", () => clearTimeout(timer));
    }
    const frame = (token) => ({
      object: "chat.completion.chunk",
      choices: [{ index: 0, delta: { content: `${token} ` } }],
    });
    if (behaviour === "demo-stall") return streamTokens(response, frame, { stopAfter: 3 });
    if (body.stream === true) return streamTokens(response, frame);
    return json(response, 200, completion(TOKENS.join(" ")));
  }

  json(response, 404, { error: { message: "not found at the chat provider" } });
}

// --- messages --------------------------------------------------------------

async function messagesService(request, response) {
  const url = new URL(request.url, "https://messages");
  if (request.method === "POST" && url.pathname === "/v1/messages") {
    await readJson(request);
    return streamTokens(response, (token) => ({
      type: "content_block_delta",
      delta: { type: "text_delta", text: `${token} ` },
    }));
  }
  json(response, 404, { error: { message: "not found at the messages provider" } });
}

// --- embeddings ------------------------------------------------------------

async function embeddingsService(request, response) {
  const url = new URL(request.url, "http://embeddings");
  if (request.method === "POST" && url.pathname === "/v1/embeddings") {
    const body = await readJson(request);
    const inputs = Array.isArray(body.input) ? body.input.slice(0, 16) : [body.input];
    return json(response, 200, {
      object: "list",
      data: inputs.map((_, index) => ({
        object: "embedding",
        index,
        embedding: [0.12, -0.03, 0.57, 0.31],
      })),
    });
  }
  json(response, 404, { error: { message: "not found at the embeddings provider" } });
}

// --- local -----------------------------------------------------------------

async function localService(request, response) {
  const url = new URL(request.url, "http://local");
  if (request.method === "POST" && url.pathname === "/v1/chat/completions") {
    await readJson(request);
    // Generation holds a GPU slot for a while; the gateway caps how many run.
    const timer = setTimeout(() => json(response, 200, completion("from the local model")), GPU_MS);
    return response.on("close", () => clearTimeout(timer));
  }
  json(response, 404, { error: { message: "not found at the local model", path: url.pathname } });
}

// --- start -----------------------------------------------------------------

const first = (value) => (Array.isArray(value) ? value[0] : value) ?? "";

/**
 * Wraps a service so each request is reported to `onRequest` before it is
 * served: what the provider received, which is what the gateway sent.
 */
function observed(provider, service, onRequest) {
  return (request, response) => {
    onRequest({
      provider,
      requestId: first(request.headers["x-request-id"]),
      method: request.method,
      path: request.url,
      forwardedProto: first(request.headers["x-forwarded-proto"]),
      forwardedFor: first(request.headers["x-forwarded-for"]),
      authorization: first(request.headers.authorization),
      demoCase: first(request.headers["x-demo-case"]),
    });
    Promise.resolve(service(request, response)).catch((error) => {
      if (!response.headersSent) json(response, 500, { error: { message: String(error) } });
    });
  };
}

export function startProviders({ onRequest = () => {} } = {}) {
  const servers = [
    [http.createServer(observed("chat", chatService, onRequest)), 4001, "chat"],
    [
      https.createServer(
        { key: read("certs/messages.key"), cert: read("certs/messages.pem") },
        observed("messages", messagesService, onRequest),
      ),
      4002,
      "messages",
    ],
    [http.createServer(observed("embeddings", embeddingsService, onRequest)), 4003, "embeddings"],
    [http.createServer(observed("local", localService, onRequest)), 4004, "local"],
  ];

  // The chat provider drops idle connections quickly. The gateway pools
  // connections, so this is how a pooled connection goes stale.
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
