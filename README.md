# gilmore

A Layer 7 API gateway with JWT authentication, reverse proxy, API composition, and **federated OpenAPI gateway** support — built with Rust and axum.

Inspired by [Apollo Federation for GraphQL](https://www.apollographql.com/docs/federation/), the federated mode lets you run many independent services that each publish their own OpenAPI spec. Gilmore automatically:

1. Fetches and caches the OpenAPI spec from each upstream at startup.
2. Discovers routes from all specs and exposes them through a single gateway.
3. For any matching path, **fans out** to every upstream that serves that path and **merges** their responses.
4. Recursively resolves `$ref` schema references across services — e.g., a product `id` returned by the reviews service is automatically resolved to the full product object by calling the products service.

See the original blog post: [Proposal: Federated OpenAPI Gateway](https://www.nathanvangheem.com/posts/2021/04/19/federated-rest-api-gw.html)

---

## Requirements

- Rust (stable)
- Docker + Docker Compose (for mock upstream services)

---

## Running (Federated Mode)

**1. Start the three federated mock services:**

```sh
docker compose up
```

This starts:
- `users-service` on `localhost:3001` — owns the `User` schema (`id`, `name`)
- `reviews-service` on `localhost:3002` — extends `User` with `reviews`; holds a `Product` foreign key (`id` only)
- `products-service` on `localhost:3003` — owns the `Product` schema (`id`, `name`)

**2. Start the gateway:**

```sh
make run
```

The gateway reads `gilmore.yaml`, fetches the OpenAPI spec from each upstream (via `openapi_url`), and registers a federated catch-all route. It listens on `http://localhost:8080`.

**Full Docker stack** (gateway + upstreams all in Docker):

```sh
docker compose --profile full up
```

---

## How It Works

### Service schemas (federated pattern)

**users-service** (`GET /users/{user_id}`) returns:
```json
{ "id": "1", "name": "Isaac Newton" }
```

**reviews-service** (`GET /users/{user_id}`) extends the same `User` with:
```json
{ "reviews": [{ "body": "Great!", "product": { "id": "1" } }] }
```

**products-service** (`GET /products/{product_id}`) owns the full `Product`:
```json
{ "id": "1", "name": "Principia Mathematica" }
```

### Gateway resolution for `GET /users/1`

1. Both `users-service` and `reviews-service` match `/users/{user_id}` — fan out concurrently.
2. Merge responses: `{ id, name, reviews: [{ body, product: { id } }] }`
3. Walk the merged result; `reviews[].product` has an `id` but is missing `name`.
4. Call `products-service GET /products/1` and `GET /products/2` to fill in the `name` fields.
5. Return the fully composed response.

### Final response

```json
{
  "id": "1",
  "name": "Isaac Newton",
  "reviews": [
    {
      "body": "Principia is a masterpiece",
      "product": { "id": "1", "name": "Principia Mathematica" }
    },
    {
      "body": "Opticks is underrated",
      "product": { "id": "2", "name": "Relativity: The Special and General Theory" }
    }
  ]
}
```

---

## Example requests

### Health check

```sh
curl http://localhost:8080/health
```

### Federated user (users + reviews + products resolved)

```sh
# Single user — triggers fan-out to users + reviews, then resolves each product
curl http://localhost:8080/users/1
curl http://localhost:8080/users/2
curl http://localhost:8080/users/3

# List users (served by users-service only)
curl http://localhost:8080/users
```

### Direct product lookup

```sh
curl http://localhost:8080/products/1
curl http://localhost:8080/products
```

---

## E2E tests

The repository includes a very small end-to-end suite that is intentionally kept out of the normal `make test` path.

Run it with:

```sh
make test-e2e
```

What it does:

- starts the existing Docker Compose full stack with `docker compose --profile full up --build -d`
- waits for the gateway health endpoint on `http://127.0.0.1:8080/health`
- runs the ignored Rust test target in `tests/e2e_tests.rs`
- tears the stack down automatically when finished

The suite makes real HTTP assertions against the running gateway, including health, a federated user lookup, and a 404 path check.

If needed, point the tests at a different gateway with `GILMORE_E2E_BASE_URL`:

```sh
GILMORE_E2E_BASE_URL=http://127.0.0.1:8081 cargo test --test e2e_tests -- --ignored
```

---

## Configuration

### `gilmore.yaml` (federated mode)

```yaml
upstreams:
  users-service:
    url: "http://localhost:3001"
    openapi_url: "http://localhost:3001/openapi.json"   # ← enables federated discovery

  reviews-service:
    url: "http://localhost:3002"
    openapi_url: "http://localhost:3002/openapi.json"

  products-service:
    url: "http://localhost:3003"
    openapi_url: "http://localhost:3003/openapi.json"

federated:
  path_prefix: ""   # mount at root; use "/api" to scope under a prefix
  auth: none        # or: require_jwt

routes: []          # no manual routes needed in federated mode
```

### Adding `openapi_url` to an upstream

Any upstream with `openapi_url` set automatically participates in federated resolution. Upstreams without it are still available for explicit proxy/composition routes.

### `gilmore.docker.yaml`

Same configuration with Docker service-name URLs (`http://users-service:3001`), used when running the full stack with `--profile full`.

### Observability

Prometheus metrics are optional and exposed on a configurable path when `observability.metrics.enabled` is `true`.

OTel tracing is optional and enabled with `observability.tracing.enabled`. When enabled, Gilmore exports spans to the configured OTLP HTTP endpoint and propagates W3C trace context to upstream services.

```yaml
observability:
  log_level: "info"
  log_format: "json"

  metrics:
    enabled: true
    path: "/metrics"

  tracing:
    enabled: true
    service_name: "gilmore"
    otlp_endpoint: "http://localhost:4318/v1/traces"
```

---

## Traditional proxy / composition routes

You can mix federated and explicit routes. Add entries under `routes:` just as before:

```yaml
routes:
  - name: protected-orders
    methods: ["GET", "POST"]
    path: "/api/orders/{*path}"
    upstream: orders-service
    auth: require_jwt
```

Explicit routes take precedence over the federated catch-all.
