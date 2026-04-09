#!/usr/bin/env node
/**
 * Example gRPC External Auth Provider for Gilmore
 * ================================================
 * Implements the `AuthProvider.ValidateStream` bidirectional-streaming RPC
 * defined in `proto/auth.proto`.  Gilmore calls this when a route is configured
 * with `auth: require_external_grpc`.
 *
 * Protocol summary
 * ----------------
 * - Gilmore opens ONE long-lived bidirectional stream per process startup.
 * - For each incoming HTTP request, Gilmore sends a `StreamValidateRequest`
 *   containing a monotonic `request_id` and the request metadata.
 * - This server must reply with a `StreamValidateResponse` that echoes the
 *   same `request_id` alongside the allow/deny decision.
 * - Responses do NOT need to arrive in the same order as requests —  Gilmore
 *   matches them by `request_id`.
 *
 * Auth logic
 * ----------
 * This example grants access to any request carrying:
 *   Authorization: Bearer valid-token
 *
 * Replace the `validateRequest` function with your real implementation
 * (JWT decode, DB lookup, policy engine call, etc.).
 *
 * Dependencies
 * ------------
 *   npm install @grpc/grpc-js @grpc/proto-loader
 *
 * Usage
 *   node grpc-auth-server.js
 *   GRPC_PORT=50051 node grpc-auth-server.js
 */

'use strict';

const path = require('path');
const grpc = require('@grpc/grpc-js');
const protoLoader = require('@grpc/proto-loader');

const GRPC_PORT = parseInt(process.env.GRPC_PORT ?? '50051', 10);

// ---------------------------------------------------------------------------
// Proto loading
// Resolve the proto file relative to the project root (two levels up from
// docker/example-auth-providers/).
// ---------------------------------------------------------------------------

const PROTO_PATH = path.resolve(__dirname, '../../proto/auth.proto');

const packageDefinition = protoLoader.loadSync(PROTO_PATH, {
  keepCase: true,
  longs: String,
  enums: String,
  defaults: true,
  oneofs: true,
});

const protoDescriptor = grpc.loadPackageDefinition(packageDefinition);
const authProto = protoDescriptor.gilmore.auth.v1;

// ---------------------------------------------------------------------------
// Auth logic — replace this with your real implementation
// ---------------------------------------------------------------------------

/**
 * Decide whether to allow the request.
 *
 * @param {object} req
 * @param {string} req.path
 * @param {string} req.method
 * @param {Record<string, string>} req.headers
 * @returns {{ allowed: boolean, deny_reason?: string, context?: Record<string,string> }}
 */
function validateRequest({ path: reqPath, method, headers }) {
  const authHeader = headers['authorization'] ?? '';

  if (!authHeader.startsWith('Bearer ')) {
    return { allowed: false, deny_reason: 'missing or malformed Authorization header' };
  }

  const token = authHeader.slice('Bearer '.length);

  // ── Demo: accept only the hard-coded token "valid-token" ────────────────
  // Replace this with real token-validation logic.
  if (token !== 'valid-token') {
    return { allowed: false, deny_reason: 'invalid token' };
  }

  return {
    allowed: true,
    context: {
      user_id: '42',
      role: 'admin',
      auth_method: 'grpc',
    },
  };
}

// ---------------------------------------------------------------------------
// gRPC service implementation
// ---------------------------------------------------------------------------

/**
 * Handle the bidirectional ValidateStream RPC.
 * `call` is a duplex stream: read StreamValidateRequest, write StreamValidateResponse.
 */
function validateStream(call) {
  console.log('ValidateStream opened');

  call.on('data', (streamReq) => {
    const { request_id, request } = streamReq;

    if (!request) {
      // Malformed — send a denial to unblock the caller.
      call.write({
        request_id,
        response: { allowed: false, deny_reason: 'empty request payload', context: {} },
      });
      return;
    }

    const { path: reqPath = '', method = '', headers = {} } = request;

    let result;
    try {
      result = validateRequest({ path: reqPath, method, headers });
    } catch (err) {
      console.error(`validateRequest threw for request_id=${request_id}:`, err);
      call.write({
        request_id,
        response: { allowed: false, deny_reason: 'internal auth error', context: {} },
      });
      return;
    }

    const logLine = result.allowed
      ? `ALLOW  ${method} ${reqPath}  (request_id=${request_id})`
      : `DENY   ${method} ${reqPath}  (request_id=${request_id}) — ${result.deny_reason}`;
    console.log(logLine);

    call.write({
      request_id,
      response: {
        allowed:     result.allowed,
        deny_reason: result.deny_reason ?? '',
        context:     result.context ?? {},
      },
    });
  });

  call.on('end', () => {
    console.log('ValidateStream closed by client');
    call.end();
  });

  call.on('error', (err) => {
    console.error('ValidateStream error:', err.message);
  });
}

// ---------------------------------------------------------------------------
// Server bootstrap
// ---------------------------------------------------------------------------

const server = new grpc.Server();

server.addService(authProto.AuthProvider.service, { validateStream });

server.bindAsync(
  `0.0.0.0:${GRPC_PORT}`,
  grpc.ServerCredentials.createInsecure(),
  (err, port) => {
    if (err) {
      console.error('Failed to bind gRPC server:', err);
      process.exit(1);
    }
    console.log(`gRPC auth provider listening on port ${port}`);
  }
);
