//! gRPC external auth provider client.
//!
//! Opens a single long-lived bidirectional `AuthProvider.ValidateStream` RPC
//! to the configured endpoint.  All in-flight validation requests share that
//! one stream, multiplexed by a monotonically-increasing `request_id`.
//!
//! The design:
//!
//! 1. `GrpcExternalValidator::connect()` establishes the gRPC channel and
//!    immediately starts the `ValidateStream` RPC.
//! 2. A background Tokio task reads responses from the stream and routes them
//!    back to the waiting caller via a `tokio::sync::oneshot` channel stored in
//!    a `DashMap<u64, oneshot::Sender<…>>`.
//! 3. `validate()` increments an `AtomicU64` request counter, registers a
//!    oneshot channel in the map, sends the request on the outbound `mpsc`
//!    channel (which feeds the stream), then awaits the oneshot.
//!
//! If the stream is broken the background task signals all pending callers with
//! an error.  Reconnection is not implemented here — the gateway process should
//! be restarted in that case (or a future enhancement can add exponential-backoff
//! reconnect logic).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use dashmap::DashMap;
use tokio::sync::{mpsc, oneshot};
use tonic::transport::Channel;
use tonic::Request;

use crate::config::ExternalGrpcAuthConfig;

use super::AuthError;

// Include the prost-generated code from build.rs.
pub mod proto {
    tonic::include_proto!("gilmore.auth.v1");
}

use proto::{
    StreamValidateRequest, StreamValidateResponse, ValidateRequest,
    auth_provider_client::AuthProviderClient,
};

// ---------------------------------------------------------------------------
// Internal types
// ---------------------------------------------------------------------------

type PendingMap = DashMap<u64, oneshot::Sender<Result<StreamValidateResponse, AuthError>>>;

// ---------------------------------------------------------------------------
// Validator
// ---------------------------------------------------------------------------

/// Validates incoming requests via a shared bidirectional gRPC stream.
#[derive(Clone)]
pub struct GrpcExternalValidator {
    /// Monotonically increasing request ID counter.
    next_id: Arc<AtomicU64>,
    /// Sender side of the channel that feeds the outbound gRPC stream.
    tx: mpsc::Sender<StreamValidateRequest>,
    /// Map from in-flight request_id → oneshot sender to deliver the response.
    pending: Arc<PendingMap>,
    /// Per-request timeout.
    timeout: Duration,
}

impl GrpcExternalValidator {
    /// Connect to the gRPC auth provider and start the background reader task.
    pub async fn connect(cfg: &ExternalGrpcAuthConfig) -> Result<Self, AuthError> {
        let endpoint = cfg.endpoint.clone();
        let timeout = Duration::from_millis(cfg.timeout_ms);

        let channel = Channel::from_shared(endpoint.clone())
            .map_err(|e| {
                AuthError::ExternalProvider(format!("invalid gRPC endpoint '{endpoint}': {e}"))
            })?
            .connect()
            .await
            .map_err(|e| {
                AuthError::ExternalProvider(format!(
                    "failed to connect to gRPC auth provider at '{endpoint}': {e}"
                ))
            })?;

        let mut client = AuthProviderClient::new(channel);

        // mpsc channel: gateway sends requests → gRPC outbound stream.
        // Buffer of 512 keeps latency low without blocking callers.
        let (tx, mut rx) = mpsc::channel::<StreamValidateRequest>(512);

        // Convert the mpsc receiver into a stream for tonic.
        let outbound = async_stream::stream! {
            while let Some(msg) = rx.recv().await {
                yield msg;
            }
        };

        let response = client
            .validate_stream(Request::new(outbound))
            .await
            .map_err(|e| {
                AuthError::ExternalProvider(format!(
                    "failed to open ValidateStream RPC: {e}"
                ))
            })?;

        let pending: Arc<PendingMap> = Arc::new(DashMap::new());
        let pending_bg = Arc::clone(&pending);

        // Background task: drain inbound responses and route to waiters.
        tokio::spawn(async move {
            let mut inbound = response.into_inner();
            loop {
                match tonic::Streaming::message(&mut inbound).await {
                    Ok(Some(resp)) => {
                        if let Some((_, sender)) = pending_bg.remove(&resp.request_id) {
                            let _ = sender.send(Ok(resp));
                        }
                    }
                    Ok(None) => {
                        // Stream closed by the server.
                        tracing::warn!("gRPC auth provider closed the ValidateStream");
                        // Fail all pending requests.
                        drain_pending_with_error(
                            &pending_bg,
                            "gRPC auth provider closed the stream",
                        );
                        break;
                    }
                    Err(e) => {
                        tracing::error!(error = %e, "gRPC auth stream read error");
                        drain_pending_with_error(
                            &pending_bg,
                            &format!("gRPC auth stream error: {e}"),
                        );
                        break;
                    }
                }
            }
        });

        Ok(Self {
            next_id: Arc::new(AtomicU64::new(1)),
            tx,
            pending,
            timeout,
        })
    }

    /// Validate an incoming HTTP request.  Returns `Ok(context)` if allowed.
    pub async fn validate(
        &self,
        path: &str,
        method: &str,
        headers: &HashMap<String, String>,
    ) -> Result<HashMap<String, String>, AuthError> {
        let request_id = self.next_id.fetch_add(1, Ordering::Relaxed);

        let (resp_tx, resp_rx) = oneshot::channel();
        self.pending.insert(request_id, resp_tx);

        let msg = StreamValidateRequest {
            request_id,
            request: Some(ValidateRequest {
                path: path.to_owned(),
                method: method.to_owned(),
                headers: headers.clone(),
            }),
        };

        self.tx.send(msg).await.map_err(|_| {
            self.pending.remove(&request_id);
            AuthError::ExternalProvider(
                "gRPC auth provider stream send failed (stream closed)".to_string(),
            )
        })?;

        let resp = tokio::time::timeout(self.timeout, resp_rx)
            .await
            .map_err(|_| {
                self.pending.remove(&request_id);
                AuthError::ExternalProvider(format!(
                    "gRPC auth provider timed out after {}ms",
                    self.timeout.as_millis()
                ))
            })?
            .map_err(|_| {
                AuthError::ExternalProvider(
                    "gRPC auth provider response channel dropped".to_string(),
                )
            })??;

        let decision = resp.response.ok_or_else(|| {
            AuthError::ExternalProvider(
                "gRPC auth provider sent an empty response".to_string(),
            )
        })?;

        if decision.allowed {
            Ok(decision.context)
        } else {
            let reason = if decision.deny_reason.is_empty() {
                "denied by gRPC auth provider".to_string()
            } else {
                decision.deny_reason
            };
            Err(AuthError::ExternalProvider(reason))
        }
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn drain_pending_with_error(pending: &PendingMap, msg: &str) {
    let keys: Vec<u64> = pending.iter().map(|e| *e.key()).collect();
    for key in keys {
        if let Some((_, sender)) = pending.remove(&key) {
            let _ = sender.send(Err(AuthError::ExternalProvider(msg.to_owned())));
        }
    }
}
