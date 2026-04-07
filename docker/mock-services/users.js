#!/usr/bin/env node
// Mock users-service — listens on PORT (default 3001)
// Federated pattern: owns the User schema; also exposes /users/{id} that
// returns only the fields this service owns (id, name).
"use strict";

const http = require("http");
const PORT = process.env.PORT || 3001;

const USERS = {
  "1": { id: "1", name: "Isaac Newton" },
  "2": { id: "2", name: "Albert Einstein" },
  "3": { id: "3", name: "Galileo Galilei" },
};

// OpenAPI spec following the federated pattern from the blog post:
//   - Defines the User schema with (id, name)
//   - Exposes GET /users/{user_id} that returns a User
//   - The gateway merges schemas with the same name from other services
const OPENAPI_SPEC = {
  openapi: "3.1.0",
  info: {
    title: "Users Service",
    version: "1.0.0",
    description: "Federated users service — owns user identity data (id, name)",
  },
  servers: [{ url: `http://localhost:${PORT}` }],
  paths: {
    "/users": {
      get: {
        operationId: "listUsers",
        summary: "List all users",
        tags: ["users"],
        responses: {
          "200": {
            description: "List of users",
            content: {
              "application/json": {
                schema: {
                  type: "object",
                  properties: {
                    items: {
                      type: "array",
                      items: { $ref: "#/components/schemas/User" },
                    },
                  },
                  required: ["items"],
                },
              },
            },
          },
        },
      },
    },
    "/users/{user_id}": {
      get: {
        operationId: "getUserById",
        summary: "Get user by ID",
        tags: ["users"],
        parameters: [
          {
            name: "user_id",
            in: "path",
            required: true,
            schema: { type: "string" },
            description: "User ID",
            example: "1",
          },
        ],
        responses: {
          "200": {
            description: "User found",
            content: {
              "application/json": {
                schema: { $ref: "#/components/schemas/User" },
              },
            },
          },
          "404": {
            description: "User not found",
            content: {
              "application/json": {
                schema: { $ref: "#/components/schemas/Error" },
              },
            },
          },
        },
      },
    },
    "/health": {
      get: {
        operationId: "healthCheck",
        summary: "Health check",
        tags: ["ops"],
        responses: {
          "200": {
            description: "Service is healthy",
            content: {
              "application/json": {
                schema: { $ref: "#/components/schemas/HealthResponse" },
              },
            },
          },
        },
      },
    },
  },
  components: {
    schemas: {
      // User schema: this service owns only id + name.
      // The reviews-service also has a User schema with a `reviews` field —
      // the federated gateway merges both into the composite User.
      User: {
        type: "object",
        properties: {
          id:   { type: "string", example: "1" },
          name: { type: "string", example: "Isaac Newton" },
        },
        required: ["id", "name"],
      },
      Error: {
        type: "object",
        properties: {
          error: { type: "string", example: "user not found" },
        },
        required: ["error"],
      },
      HealthResponse: {
        type: "object",
        properties: {
          status:  { type: "string", example: "ok" },
          service: { type: "string", example: "users-service" },
        },
        required: ["status", "service"],
      },
    },
  },
};

function json(res, status, body) {
  const payload = JSON.stringify(body, null, 2);
  res.writeHead(status, {
    "Content-Type": "application/json",
    "Content-Length": Buffer.byteLength(payload),
  });
  res.end(payload);
}

const server = http.createServer((req, res) => {
  const url = req.url.split("?")[0];
  console.log(`[users-service] ${req.method} ${req.url}`);

  // OpenAPI spec
  if (req.method === "GET" && url === "/openapi.json") {
    return json(res, 200, OPENAPI_SPEC);
  }

  // Health check
  if (url === "/health" || url === "/healthz") {
    return json(res, 200, { status: "ok", service: "users-service" });
  }

  // GET /users  → list all users
  if (req.method === "GET" && (url === "/users" || url === "/users/")) {
    return json(res, 200, { items: Object.values(USERS) });
  }

  // GET /users/:id  → single user
  const match = url.match(/^\/users\/([^/]+)$/);
  if (req.method === "GET" && match) {
    const user = USERS[match[1]];
    if (user) return json(res, 200, user);
    return json(res, 404, { error: "user not found" });
  }

  json(res, 404, { error: "not found", path: url });
});

server.listen(PORT, "0.0.0.0", () => {
  console.log(`[users-service] listening on 0.0.0.0:${PORT}`);
});
