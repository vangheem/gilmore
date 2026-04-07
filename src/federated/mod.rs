// src/federated/mod.rs
//
// Federated OpenAPI Gateway implementation.
//
// Mirrors the Python POC at https://github.com/vangheem/federated-openapi-poc
// and the blog post at https://nathanvangheem.com/posts/2021/04/19/federated-rest-api-gw.html
//
// High-level algorithm:
//  1. At startup, fetch /openapi.json from every upstream that has `openapi_url` configured.
//  2. Build a routing table: for each (path, method) found across all specs, record which
//     downstreams serve that path and what schema $ref their 200-response returns.
//  3. On an incoming request:
//     a. Match the path against all upstream path templates.
//     b. For every matching upstream, make a GET request and collect the JSON.
//     c. Merge the results (same-path upstreams contribute fields for the same schema).
//     d. Walk the merged result, looking for $ref'd sub-schemas that are only partially
//        filled — i.e., the value has an `id` but is missing fields owned by another service.
//     e. For each such sub-object, find the upstream that owns the full schema and call it
//        with the id extracted from the partial object, then merge the response in.
//     f. Recurse until no more resolution is needed.

use std::{
    collections::HashMap,
    sync::Arc,
};

use reqwest::Client;
use serde_json::{Map, Value};
use thiserror::Error;
use tracing::{debug, warn, info};

use crate::config::UpstreamConfig;

// ---------------------------------------------------------------------------
// Error type
// ---------------------------------------------------------------------------

#[derive(Debug, Error)]
pub enum FederatedError {
    #[error("failed to fetch OpenAPI spec from {url}: {err}")]
    SpecFetch { url: String, err: String },

    #[error("no upstream matched path '{0}'")]
    NoMatch(String),

    #[error("upstream request failed for {upstream} {path}: {err}")]
    UpstreamRequest {
        upstream: String,
        path: String,
        err: String,
    },
}

// ---------------------------------------------------------------------------
// Data structures
// ---------------------------------------------------------------------------

/// Full OpenAPI specification for one downstream service.
#[derive(Debug, Clone)]
pub struct DownstreamSpec {
    pub name: String,
    pub base_url: String,
    pub spec: Value,
}

impl DownstreamSpec {
    /// Resolve a local $ref like "#/components/schemas/Foo" to the schema object.
    pub fn resolve_ref(&self, ref_str: &str) -> Option<&Value> {
        if !ref_str.starts_with("#/") {
            return None;
        }
        let parts: Vec<&str> = ref_str.trim_start_matches("#/").split('/').collect();
        let mut cur = &self.spec;
        for part in parts {
            cur = cur.get(part)?;
        }
        Some(cur)
    }

    /// Return the $ref string from the 200 response of a GET operation at `path`, if any.
    pub fn response_ref_for_path(&self, path: &str) -> Option<&str> {
        let schema = self
            .spec
            .get("paths")?
            .get(path)?
            .get("get")?
            .get("responses")?
            .get("200")?
            .get("content")?
            .get("application/json")?
            .get("schema")?;
        schema.get("$ref").and_then(Value::as_str)
    }
}

// ---------------------------------------------------------------------------
// Route entry in the routing table
// ---------------------------------------------------------------------------

/// One "slot" for a given path+method pattern across all downstreams.
/// Multiple entries can exist for the same path pattern (one per downstream
/// that serves that path), enabling the federated merge.
#[derive(Debug, Clone)]
pub struct FederatedRoute {
    /// Template path, e.g. "/users/{user_id}"
    pub path_template: String,
    /// Which downstream owns this entry
    pub downstream_name: String,
    /// $ref returned by this downstream's GET 200 response, e.g. "#/components/schemas/User"
    pub response_ref: Option<String>,
}

// ---------------------------------------------------------------------------
// Core engine
// ---------------------------------------------------------------------------

pub struct FederatedEngine {
    pub downstreams: Vec<DownstreamSpec>,
    pub client: Client,
}

impl FederatedEngine {
    /// Build a `FederatedEngine` by fetching the OpenAPI spec from every upstream
    /// that has `openapi_url` set.
    pub async fn from_config(
        upstreams: &HashMap<String, UpstreamConfig>,
    ) -> Result<Self, FederatedError> {
        let client = Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .expect("failed to build reqwest client");

        let mut downstreams = Vec::new();

        for (name, cfg) in upstreams {
            let openapi_url = match &cfg.openapi_url {
                Some(u) => u.clone(),
                None => continue,
            };

            info!(upstream = %name, url = %openapi_url, "fetching OpenAPI spec");

            let spec: Value = client
                .get(&openapi_url)
                .send()
                .await
                .map_err(|e| FederatedError::SpecFetch {
                    url: openapi_url.clone(),
                    err: e.to_string(),
                })?
                .json()
                .await
                .map_err(|e| FederatedError::SpecFetch {
                    url: openapi_url.clone(),
                    err: e.to_string(),
                })?;

            info!(upstream = %name, "loaded OpenAPI spec");

            downstreams.push(DownstreamSpec {
                name: name.clone(),
                base_url: cfg.url.trim_end_matches('/').to_string(),
                spec,
            });
        }

        Ok(Self { downstreams, client })
    }

    /// Collect all federated routes from all downstream specs.
    pub fn routes(&self) -> Vec<FederatedRoute> {
        let mut routes = Vec::new();
        for ds in &self.downstreams {
            if let Some(paths) = ds.spec.get("paths").and_then(Value::as_object) {
                for (path, path_item) in paths {
                    if path_item.get("get").is_some() {
                        let response_ref = ds
                            .response_ref_for_path(path)
                            .map(|s| s.to_string());
                        routes.push(FederatedRoute {
                            path_template: path.clone(),
                            downstream_name: ds.name.clone(),
                            response_ref,
                        });
                    }
                }
            }
        }
        routes
    }

    /// Handle a federated request for `req_path`.
    ///
    /// Steps:
    ///  1. Find all downstreams that match the path template.
    ///  2. Fan out GETs concurrently and collect results.
    ///  3. Merge results (same-schema fields are merged).
    ///  4. Recursively resolve nested $ref objects.
    pub async fn handle(
        &self,
        req_path: &str,
        headers: &HashMap<String, String>,
    ) -> Result<Value, FederatedError> {
        // ── Step 1: find matching downstreams ─────────────────────────────────
        let matches = self.find_matches(req_path);

        if matches.is_empty() {
            return Err(FederatedError::NoMatch(req_path.to_string()));
        }

        // ── Step 2: fan out ───────────────────────────────────────────────────
        let mut result: Map<String, Value> = Map::new();
        let mut primary_ref: Option<String> = None;

        let fetches: Vec<_> = matches
            .iter()
            .map(|(resolved_path, ds, response_ref)| {
                let url = format!("{}{}", ds.base_url, resolved_path);
                let client = self.client.clone();
                let headers = headers.clone();
                let ds_name = ds.name.clone();
                let rref = response_ref.clone();
                async move {
                    let mut req = client.get(&url);
                    for (k, v) in &headers {
                        req = req.header(k.as_str(), v.as_str());
                    }
                    let resp = req.send().await.map_err(|e| FederatedError::UpstreamRequest {
                        upstream: ds_name.clone(),
                        path: resolved_path.clone(),
                        err: e.to_string(),
                    })?;
                    let body: Value = resp.json().await.map_err(|e| {
                        FederatedError::UpstreamRequest {
                            upstream: ds_name.clone(),
                            path: resolved_path.clone(),
                            err: e.to_string(),
                        }
                    })?;
                    Ok::<_, FederatedError>((ds_name, rref, body))
                }
            })
            .collect();

        let fetch_results = futures::future::join_all(fetches).await;

        for res in fetch_results {
            match res {
                Ok((ds_name, rref, body)) => {
                    debug!(downstream = %ds_name, "merge upstream response");
                    if let Value::Object(map) = body {
                        for (k, v) in map {
                            result.insert(k, v);
                        }
                    }
                    // Remember the primary $ref for nested resolution
                    if primary_ref.is_none() {
                        if let Some(r) = rref {
                            primary_ref = Some(r);
                        }
                    }
                }
                Err(e) => {
                    warn!(error = %e, "upstream fetch failed during federated fan-out");
                }
            }
        }

        // ── Step 3: resolve nested $refs ──────────────────────────────────────
        if let Some(ref_str) = &primary_ref {
            let mut merged = Value::Object(result);
            self.resolve_nested(&mut merged, ref_str, headers).await;
            Ok(merged)
        } else {
            Ok(Value::Object(result))
        }
    }

    // -------------------------------------------------------------------------
    // Internal helpers
    // -------------------------------------------------------------------------

    /// Match `req_path` against all downstream path templates.
    /// Returns a vec of (resolved_path, &DownstreamSpec, Option<$ref>).
    fn find_matches<'a>(
        &'a self,
        req_path: &str,
    ) -> Vec<(String, &'a DownstreamSpec, Option<String>)> {
        let req_parts: Vec<&str> = req_path.split('/').collect();
        let mut results = Vec::new();

        for ds in &self.downstreams {
            if let Some(paths) = ds.spec.get("paths").and_then(Value::as_object) {
                'path_loop: for (tmpl, path_item) in paths {
                    // Only handle GET endpoints
                    if path_item.get("get").is_none() {
                        continue;
                    }

                    let tmpl_parts: Vec<&str> = tmpl.split('/').collect();
                    if tmpl_parts.len() != req_parts.len() {
                        continue;
                    }

                    // Try to match each segment
                    let mut resolved = String::new();
                    for (i, (tmpl_seg, req_seg)) in
                        tmpl_parts.iter().zip(req_parts.iter()).enumerate()
                    {
                        if i > 0 {
                            resolved.push('/');
                        }
                        if tmpl_seg.starts_with('{') && tmpl_seg.ends_with('}') {
                            // Path parameter — accept anything
                            resolved.push_str(req_seg);
                        } else if *tmpl_seg == *req_seg {
                            resolved.push_str(req_seg);
                        } else {
                            continue 'path_loop;
                        }
                    }

                    let response_ref = ds
                        .response_ref_for_path(tmpl)
                        .map(|s| s.to_string());

                    results.push((resolved, ds, response_ref));
                }
            }
        }

        results
    }

    /// Walk `value` recursively and for any object that is a $ref type
    /// (i.e., it has an `id` field but is missing properties owned by another
    /// downstream), fetch and merge the missing data.
    ///
    /// This is the recursive resolution step from the Python POC's `result_merger`.
    #[async_recursion::async_recursion]
    async fn resolve_nested(
        &self,
        value: &mut Value,
        ref_str: &str,
        headers: &HashMap<String, String>,
    ) {
        // Gather (property_name, $ref, is_array) for this ref's schema
        let props = self.collect_ref_properties(ref_str);

        for (prop_name, prop_ref, is_array) in props {
            if is_array {
                if let Some(arr) = value.get_mut(&prop_name).and_then(Value::as_array_mut) {
                    // For each element, resolve further
                    for item in arr.iter_mut() {
                        // Check if there are resolver paths for this sub-object
                        let sub_paths = self.find_resolver_paths(item, &prop_ref);
                        for (path, ds) in &sub_paths {
                            let url = format!("{}{}", ds.base_url, path);
                            match self.fetch_json(&url, headers).await {
                                Ok(body) => merge_into(item, body),
                                Err(e) => warn!(error = %e, "failed to resolve array item ref"),
                            }
                        }
                        // Recurse
                        self.resolve_nested(item, &prop_ref, headers).await;
                    }
                }
            } else if let Some(sub_val) = value.get_mut(&prop_name) {
                // Check if there are resolver paths for this sub-object
                let sub_paths = self.find_resolver_paths(sub_val, &prop_ref);
                for (path, ds) in &sub_paths {
                    let url = format!("{}{}", ds.base_url, path);
                    match self.fetch_json(&url, headers).await {
                        Ok(body) => merge_into(sub_val, body),
                        Err(e) => warn!(error = %e, "failed to resolve ref"),
                    }
                }
                // Recurse
                let sub_val_clone = sub_val.clone();
                self.resolve_nested(sub_val, &prop_ref, headers).await;
                let _ = sub_val_clone; // suppress unused warning
            }
        }
    }

    /// Collect all (property_name, $ref_string, is_array) tuples for a schema ref.
    /// Looks across ALL downstream specs for the named schema.
    fn collect_ref_properties(&self, ref_str: &str) -> Vec<(String, String, bool)> {
        let mut result = Vec::new();
        for ds in &self.downstreams {
            if let Some(schema) = ds.resolve_ref(ref_str) {
                if let Some(props) = schema.get("properties").and_then(Value::as_object) {
                    for (name, prop) in props {
                        if let Some(r) = prop.get("$ref").and_then(Value::as_str) {
                            result.push((name.clone(), r.to_string(), false));
                        } else if prop.get("type").and_then(Value::as_str) == Some("array") {
                            if let Some(r) = prop
                                .get("items")
                                .and_then(|i| i.get("$ref"))
                                .and_then(Value::as_str)
                            {
                                result.push((name.clone(), r.to_string(), true));
                            }
                        }
                    }
                }
            }
        }
        result
    }

    /// For a partial sub-object `value`, find all downstreams that can fill in
    /// missing fields for `ref_str`.
    ///
    /// A downstream "can fill" if:
    ///   - It has a GET endpoint returning `ref_str`
    ///   - Its schema for `ref_str` has properties the object is missing
    ///   - We can resolve the path variables from the existing object fields
    fn find_resolver_paths<'a>(
        &'a self,
        value: &Value,
        ref_str: &str,
    ) -> Vec<(String, &'a DownstreamSpec)> {
        let mut results = Vec::new();

        for ds in &self.downstreams {
            // Get the schema this downstream has for ref_str
            let schema = match ds.resolve_ref(ref_str) {
                Some(s) => s,
                None => continue,
            };

            let schema_props = match schema.get("properties").and_then(Value::as_object) {
                Some(p) => p,
                None => continue,
            };

            // Check all paths that return ref_str
            if let Some(paths) = ds.spec.get("paths").and_then(Value::as_object) {
                for (path, path_item) in paths {
                    if path_item.get("get").is_none() {
                        continue;
                    }
                    let response_ref = match ds.response_ref_for_path(path) {
                        Some(r) => r,
                        None => continue,
                    };
                    if response_ref != ref_str {
                        continue;
                    }

                    // Check if this downstream has fields the object is missing
                    let existing_keys: std::collections::HashSet<&str> = match value {
                        Value::Object(m) => m.keys().map(String::as_str).collect(),
                        _ => std::collections::HashSet::new(),
                    };
                    let schema_keys: std::collections::HashSet<&str> =
                        schema_props.keys().map(String::as_str).collect();
                    if schema_keys.is_subset(&existing_keys) {
                        // Nothing new to fetch
                        continue;
                    }

                    // Try to build a resolved path by substituting path params from value
                    if let Some(resolved) = resolve_path_template(path, value) {
                        results.push((resolved, ds));
                    }
                }
            }
        }

        results
    }

    async fn fetch_json(
        &self,
        url: &str,
        headers: &HashMap<String, String>,
    ) -> Result<Value, FederatedError> {
        let mut req = self.client.get(url);
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }
        req.send()
            .await
            .map_err(|e| FederatedError::UpstreamRequest {
                upstream: url.to_string(),
                path: String::new(),
                err: e.to_string(),
            })?
            .json()
            .await
            .map_err(|e| FederatedError::UpstreamRequest {
                upstream: url.to_string(),
                path: String::new(),
                err: e.to_string(),
            })
    }
}

// ---------------------------------------------------------------------------
// Utilities
// ---------------------------------------------------------------------------

/// Merge `source` JSON object into `target` in place.
fn merge_into(target: &mut Value, source: Value) {
    match (target, source) {
        (Value::Object(t), Value::Object(s)) => {
            for (k, v) in s {
                t.insert(k, v);
            }
        }
        _ => {}
    }
}

/// Attempt to build a concrete URL path from an OpenAPI path template
/// by substituting `{param}` placeholders with matching fields from `value`.
///
/// Example: "/products/{product_id}" + `{"id": "1"}` → "/products/1"
/// The function also tries the field `id` as a fallback for single-param paths.
fn resolve_path_template(template: &str, value: &Value) -> Option<String> {
    let mut resolved = template.to_string();
    // Find all {param} placeholders
    let mut start = 0;
    while let Some(open) = resolved[start..].find('{') {
        let abs_open = start + open;
        let close = resolved[abs_open..].find('}')?;
        let abs_close = abs_open + close;
        let param_name = &resolved[abs_open + 1..abs_close];
        // Try exact param name match first, then fall back to "id"
        let val = value
            .get(param_name)
            .or_else(|| value.get("id"))
            .and_then(Value::as_str)?;
        resolved = format!("{}{}{}", &resolved[..abs_open], val, &resolved[abs_close + 1..]);
        start = abs_open + val.len();
    }
    Some(resolved)
}

pub type SharedFederatedEngine = Arc<FederatedEngine>;
