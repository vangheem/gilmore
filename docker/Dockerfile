# docker/Dockerfile
# Multi-stage build for the gilmore gateway binary.
# Used only by the "full" profile in docker-compose.yaml.

# ── Build stage ──────────────────────────────────────────────────────────────
FROM rust:1.88-slim AS builder

# Install protoc (required by tonic_build in build.rs).
RUN apt-get update && apt-get install -y --no-install-recommends \
    protobuf-compiler \
  && rm -rf /var/lib/apt/lists/*

WORKDIR /build

# Copy build script and proto definitions first so the dependency pre-cache
# step can run tonic_build and generate the protobuf client code.
COPY build.rs ./
COPY proto ./proto

# Cache dependency compilation separately from application source.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main(){}' > src/main.rs
RUN cargo build --release
RUN rm src/main.rs

# Build the real binary.
COPY src ./src
RUN touch src/main.rs && cargo build --release

# ── Runtime stage ─────────────────────────────────────────────────────────────
FROM debian:bookworm-slim AS runtime

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
  && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=builder /build/target/release/gilmore /app/gilmore

EXPOSE 8080
ENTRYPOINT ["/app/gilmore"]
