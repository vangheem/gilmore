#!/usr/bin/env node
/**
 * Example HTTP External Auth Provider for Gilmore
 * ================================================
 * Implements the `POST /validate-request` endpoint that Gilmore calls when a
 * route is configured with `auth: require_external_http`.
 *
 * Request body (JSON):
 *   {
 *     "path":    "/api/resource",
 *     "method":  "GET",
 *     "headers": { "authorization": "Bearer <token>", ... }
 *   }
 *
 * Response body (JSON):
 *   {
 *     "allowed":     true | false,
 *     "deny_reason": "optional human-readable reason when allowed=false",
 *     "context":     { "user_id": "42", "role": "admin", ... }
 *   }
 *
 * This example grants access to any request carrying the header:
 *   Authorization: Bearer valid-token
 *
 * All other requests are denied.  You can replace the `validateRequest`
 * function with any logic you need (database lookup, JWT decode, OAuth
 * introspection, etc.).
 *
 * Usage:
 *   node http-auth-server.js
 *   PORT=4000 node http-auth-server.js
 */

'use strict';

const http = require('http');

const PORT = parseInt(process.env.PORT ?? '4000', 10);

// ---------------------------------------------------------------------------
// Auth logic — replace this with your real implementation
// ---------------------------------------------------------------------------

/**
 * Decide whether to allow the request.
 *
 * @param {object} params
 * @param {string} params.path    - HTTP path, e.g. "/users/1"
 * @param {string} params.method  - HTTP method, e.g. "GET"
 * @param {Record<string, string>} params.headers - request headers (lower-cased keys)
 * @returns {{ allowed: boolean, deny_reason?: string, context?: Record<string,string> }}
 */
function validateRequest({ path, method, headers }) {
  const authHeader = headers['authorization'] ?? '';

  if (!authHeader.startsWith('Bearer ')) {
    return { allowed: false, deny_reason: 'missing or malformed Authorization header' };
  }

  const token = authHeader.slice('Bearer '.length);

  // ── Demo: accept only the hard-coded token "valid-token" ────────────────
  // Replace this block with your real token-validation logic.
  if (token !== 'valid-token') {
    return { allowed: false, deny_reason: 'invalid token' };
  }

  // Optionally, add path-level access control:
  // if (method === 'DELETE' && !path.startsWith('/admin')) {
  //   return { allowed: false, deny_reason: 'DELETE requires admin path' };
  // }

  return {
    allowed: true,
    context: {
      user_id: '42',
      role: 'admin',
      auth_method: 'http',
    },
  };
}

// ---------------------------------------------------------------------------
// HTTP server
// ---------------------------------------------------------------------------

const server = http.createServer((req, res) => {
  // Health check for Docker / readiness probes
  if (req.method === 'GET' && req.url === '/health') {
    res.writeHead(200, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify({ status: 'ok', service: 'http-auth-provider' }));
    return;
  }

  if (req.method !== 'POST' || req.url !== '/validate-request') {
    res.writeHead(404, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify({ error: 'not found' }));
    return;
  }

  let body = '';
  req.on('data', (chunk) => { body += chunk; });
  req.on('end', () => {
    let payload;
    try {
      payload = JSON.parse(body);
    } catch {
      res.writeHead(400, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ error: 'invalid JSON body' }));
      return;
    }

    const { path = '', method = '', headers = {} } = payload;

    let result;
    try {
      result = validateRequest({ path, method, headers });
    } catch (err) {
      console.error('validateRequest threw:', err);
      res.writeHead(500, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ error: 'internal auth error' }));
      return;
    }

    const logLine = result.allowed
      ? `ALLOW  ${method} ${path}`
      : `DENY   ${method} ${path} — ${result.deny_reason}`;
    console.log(logLine);

    res.writeHead(200, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify({
      allowed:     result.allowed,
      deny_reason: result.deny_reason ?? '',
      context:     result.context ?? {},
    }));
  });
});

server.listen(PORT, () => {
  console.log(`HTTP auth provider listening on port ${PORT}`);
});
