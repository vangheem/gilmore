#!/usr/bin/env node
// Mock reviews-service — listens on PORT (default 3002)
// Federated pattern: extends the User schema with a `reviews` field,
// and defines the Review + Product (id only) schemas.
// The gateway merges User schemas from users-service and reviews-service.
"use strict";

const http = require("http");
const PORT = process.env.PORT || 3002;

// Review data keyed by user_id
const USER_REVIEWS = {
  "1": [
    { body: "Principia is a masterpiece", product: { id: "1" } },
    { body: "Opticks is underrated",      product: { id: "2" } },
  ],
  "2": [
    { body: "Relativity blew my mind",    product: { id: "2" } },
  ],
  "3": [
    { body: "Fascinating dialogue!",       product: { id: "3" } },
  ],
};

// OpenAPI spec following the federated pattern:
//   - Defines a User schema with only a `reviews` field
//     (complementary to users-service's User with id+name)
//   - Also exposes GET /users/{user_id} that returns this partial User
//   - Defines Review and a partial Product (just id — products-service owns name)
const OPENAPI_SPEC = {
  openapi: "3.1.0",
  info: {
    title: "Reviews Service",
    version: "1.0.0",
    description: "Federated reviews service — extends User with reviews; references Product by id",
  },
  servers: [{ url: `http://localhost:${PORT}` }],
  paths: {
    "/users/{user_id}": {
      get: {
        operationId: "getUserReviews",
        summary: "Get reviews for a user",
        description: "Returns the User object extended with their reviews (federated extension of User)",
        tags: ["reviews"],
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
            description: "User with reviews",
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
      // Partial User schema: only the reviews extension field.
      // The federated gateway merges this with users-service User (id, name).
      User: {
        type: "object",
        properties: {
          reviews: {
            type: "array",
            items: { $ref: "#/components/schemas/Review" },
          },
        },
      },
      Review: {
        type: "object",
        properties: {
          body:    { type: "string", example: "Great product!" },
          // Product here contains only the id; products-service provides the rest
          product: { $ref: "#/components/schemas/Product" },
        },
        required: ["body", "product"],
      },
      // Partial Product schema: just the id (foreign key).
      // products-service owns the full Product with id + name.
      Product: {
        type: "object",
        properties: {
          id: { type: "string", example: "1" },
        },
        required: ["id"],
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
          service: { type: "string", example: "reviews-service" },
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
  console.log(`[reviews-service] ${req.method} ${req.url}`);

  // OpenAPI spec
  if (req.method === "GET" && url === "/openapi.json") {
    return json(res, 200, OPENAPI_SPEC);
  }

  // Health check
  if (url === "/health" || url === "/healthz") {
    return json(res, 200, { status: "ok", service: "reviews-service" });
  }

  // GET /users/:user_id  → user's reviews
  const match = url.match(/^\/users\/([^/]+)$/);
  if (req.method === "GET" && match) {
    const reviews = USER_REVIEWS[match[1]];
    if (reviews !== undefined) {
      return json(res, 200, { reviews });
    }
    return json(res, 404, { error: "user not found" });
  }

  json(res, 404, { error: "not found", path: url });
});

server.listen(PORT, "0.0.0.0", () => {
  console.log(`[reviews-service] listening on 0.0.0.0:${PORT}`);
});
