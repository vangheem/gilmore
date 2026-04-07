#!/usr/bin/env node
// Mock products-service — listens on PORT (default 3003)
// Federated pattern: owns the Product schema with (id, name).
// The reviews-service references Product by id; the gateway resolves
// the full Product by calling GET /products/{product_id} here.
"use strict";

const http = require("http");
const PORT = process.env.PORT || 3003;

const PRODUCTS = {
  "1": { id: "1", name: "Principia Mathematica" },
  "2": { id: "2", name: "Relativity: The Special and General Theory" },
  "3": { id: "3", name: "Dialogue Concerning the Two Chief World Systems" },
};

// OpenAPI spec following the federated pattern:
//   - Defines the authoritative Product schema with (id, name)
//   - Exposes GET /products/{product_id} returning a full Product
//   - The gateway resolves Product $refs in reviews using this endpoint
const OPENAPI_SPEC = {
  openapi: "3.1.0",
  info: {
    title: "Products Service",
    version: "1.0.0",
    description: "Federated products service — owns full product data (id, name)",
  },
  servers: [{ url: `http://localhost:${PORT}` }],
  paths: {
    "/products/{product_id}": {
      get: {
        operationId: "getProductById",
        summary: "Get product by ID",
        tags: ["products"],
        parameters: [
          {
            name: "product_id",
            in: "path",
            required: true,
            schema: { type: "string" },
            description: "Product ID",
            example: "1",
          },
        ],
        responses: {
          "200": {
            description: "Product found",
            content: {
              "application/json": {
                schema: { $ref: "#/components/schemas/Product" },
              },
            },
          },
          "404": {
            description: "Product not found",
            content: {
              "application/json": {
                schema: { $ref: "#/components/schemas/Error" },
              },
            },
          },
        },
      },
    },
    "/products": {
      get: {
        operationId: "listProducts",
        summary: "List all products",
        tags: ["products"],
        responses: {
          "200": {
            description: "List of products",
            content: {
              "application/json": {
                schema: {
                  type: "object",
                  properties: {
                    items: {
                      type: "array",
                      items: { $ref: "#/components/schemas/Product" },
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
      // Authoritative Product schema with all fields.
      // reviews-service has a partial Product (id only) — the gateway merges
      // the full product data in when resolving $refs.
      Product: {
        type: "object",
        properties: {
          id:   { type: "string", example: "1" },
          name: { type: "string", example: "Principia Mathematica" },
        },
        required: ["id", "name"],
      },
      Error: {
        type: "object",
        properties: {
          error: { type: "string", example: "product not found" },
        },
        required: ["error"],
      },
      HealthResponse: {
        type: "object",
        properties: {
          status:  { type: "string", example: "ok" },
          service: { type: "string", example: "products-service" },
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
  console.log(`[products-service] ${req.method} ${req.url}`);

  // OpenAPI spec
  if (req.method === "GET" && url === "/openapi.json") {
    return json(res, 200, OPENAPI_SPEC);
  }

  // Health check
  if (url === "/health" || url === "/healthz") {
    return json(res, 200, { status: "ok", service: "products-service" });
  }

  // GET /products  → list all products
  if (req.method === "GET" && (url === "/products" || url === "/products/")) {
    return json(res, 200, { items: Object.values(PRODUCTS) });
  }

  // GET /products/:product_id  → single product
  const match = url.match(/^\/products\/([^/]+)$/);
  if (req.method === "GET" && match) {
    const product = PRODUCTS[match[1]];
    if (product) return json(res, 200, product);
    return json(res, 404, { error: "product not found" });
  }

  json(res, 404, { error: "not found", path: url });
});

server.listen(PORT, "0.0.0.0", () => {
  console.log(`[products-service] listening on 0.0.0.0:${PORT}`);
});
