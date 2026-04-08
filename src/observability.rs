use std::{sync::Arc, time::Instant};

use axum::{
    extract::Request,
    http::{HeaderMap, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use opentelemetry::{
    KeyValue, global,
    trace::{TraceContextExt, TracerProvider as _},
};
use opentelemetry_http::{HeaderExtractor, HeaderInjector};
use opentelemetry_otlp::WithExportConfig;
use opentelemetry_sdk::{Resource, propagation::TraceContextPropagator, trace::SdkTracerProvider};
use prometheus::{
    Encoder, HistogramOpts, HistogramVec, IntCounterVec, IntGauge, Opts, Registry, TextEncoder,
};
use tracing::Span;
use tracing_opentelemetry::{OpenTelemetrySpanExt, layer as otel_layer};
use tracing_subscriber::{
    EnvFilter, Registry as TracingRegistry, fmt, layer::SubscriberExt, util::SubscriberInitExt,
};

use crate::config::{LogFormat, ObservabilityConfig};

#[derive(Clone)]
pub struct MetricsState {
    registry: Registry,
    requests_total: IntCounterVec,
    request_duration_seconds: HistogramVec,
    inflight_requests: IntGauge,
}

impl MetricsState {
    fn new() -> Result<Self, prometheus::Error> {
        let registry = Registry::new();

        let requests_total = IntCounterVec::new(
            Opts::new(
                "gilmore_http_requests_total",
                "Total number of HTTP requests handled by gilmore",
            ),
            &["method", "route", "status"],
        )?;

        let request_duration_seconds = HistogramVec::new(
            HistogramOpts::new(
                "gilmore_http_request_duration_seconds",
                "HTTP request latency in seconds",
            ),
            &["method", "route", "status"],
        )?;

        let inflight_requests = IntGauge::with_opts(Opts::new(
            "gilmore_http_inflight_requests",
            "Current number of in-flight HTTP requests",
        ))?;

        registry.register(Box::new(requests_total.clone()))?;
        registry.register(Box::new(request_duration_seconds.clone()))?;
        registry.register(Box::new(inflight_requests.clone()))?;

        Ok(Self {
            registry,
            requests_total,
            request_duration_seconds,
            inflight_requests,
        })
    }

    fn render(&self) -> Result<String, prometheus::Error> {
        let metric_families = self.registry.gather();
        let encoder = TextEncoder::new();
        let mut output = Vec::new();
        encoder.encode(&metric_families, &mut output)?;
        String::from_utf8(output).map_err(|err| prometheus::Error::Msg(err.to_string()))
    }
}

#[derive(Clone)]
pub struct AppObservability {
    metrics: Option<Arc<MetricsState>>,
}

impl AppObservability {
    pub fn from_config(cfg: Option<&ObservabilityConfig>) -> anyhow::Result<Self> {
        let metrics_enabled = cfg
            .and_then(|obs| obs.metrics.as_ref())
            .map(|metrics| metrics.enabled)
            .unwrap_or(false);

        let metrics = if metrics_enabled {
            Some(Arc::new(MetricsState::new()?))
        } else {
            None
        };

        Ok(Self { metrics })
    }

    pub fn metrics_path(&self, cfg: Option<&ObservabilityConfig>) -> Option<String> {
        let metrics_cfg = cfg.and_then(|obs| obs.metrics.as_ref())?;
        if metrics_cfg.enabled {
            Some(metrics_cfg.path.clone())
        } else {
            None
        }
    }

    pub fn metrics(&self) -> Option<Arc<MetricsState>> {
        self.metrics.clone()
    }
}

pub struct ObservabilityGuard {
    tracer_provider: Option<SdkTracerProvider>,
}

impl ObservabilityGuard {
    pub fn new(tracer_provider: Option<SdkTracerProvider>) -> Self {
        Self { tracer_provider }
    }
}

impl Drop for ObservabilityGuard {
    fn drop(&mut self) {
        if let Some(provider) = &self.tracer_provider {
            let _ = provider.shutdown();
        }
    }
}

pub fn setup(
    cfg: Option<&ObservabilityConfig>,
) -> anyhow::Result<(AppObservability, ObservabilityGuard)> {
    let tracer_provider = build_tracer_provider(cfg)?;
    init_tracing(cfg, tracer_provider.clone())?;
    let app = AppObservability::from_config(cfg)?;
    let guard = ObservabilityGuard::new(tracer_provider);
    Ok((app, guard))
}

fn init_tracing(
    cfg: Option<&ObservabilityConfig>,
    tracer_provider: Option<SdkTracerProvider>,
) -> anyhow::Result<()> {
    let env_filter = build_env_filter(cfg);
    let log_format = cfg
        .and_then(|obs| obs.log_format.clone())
        .unwrap_or_default();

    global::set_text_map_propagator(TraceContextPropagator::new());

    match (log_format, tracer_provider) {
        (LogFormat::Json, Some(provider)) => {
            global::set_tracer_provider(provider.clone());
            let tracer = provider.tracer("gilmore");

            TracingRegistry::default()
                .with(env_filter)
                .with(fmt::layer().json())
                .with(otel_layer().with_tracer(tracer))
                .init();
        }
        (LogFormat::Pretty, Some(provider)) => {
            global::set_tracer_provider(provider.clone());
            let tracer = provider.tracer("gilmore");

            TracingRegistry::default()
                .with(env_filter)
                .with(fmt::layer())
                .with(otel_layer().with_tracer(tracer))
                .init();
        }
        (LogFormat::Json, None) => {
            TracingRegistry::default()
                .with(env_filter)
                .with(fmt::layer().json())
                .init();
        }
        (LogFormat::Pretty, None) => {
            TracingRegistry::default()
                .with(env_filter)
                .with(fmt::layer())
                .init();
        }
    }

    Ok(())
}

fn build_env_filter(cfg: Option<&ObservabilityConfig>) -> EnvFilter {
    let log_level = cfg
        .and_then(|obs| obs.log_level.as_deref())
        .unwrap_or("info");

    EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(log_level))
}

fn build_tracer_provider(
    cfg: Option<&ObservabilityConfig>,
) -> anyhow::Result<Option<SdkTracerProvider>> {
    let tracing_cfg = cfg.and_then(|obs| obs.tracing.as_ref());
    let Some(tracing_cfg) = tracing_cfg else {
        return Ok(None);
    };

    if !tracing_cfg.enabled {
        return Ok(None);
    }

    let endpoint = tracing_cfg.otlp_endpoint.as_deref().ok_or_else(|| {
        anyhow::anyhow!("observability.tracing.otlp_endpoint is required when tracing is enabled")
    })?;

    let exporter = opentelemetry_otlp::SpanExporter::builder()
        .with_http()
        .with_endpoint(endpoint)
        .build()?;

    let resource = Resource::builder()
        .with_service_name(
            tracing_cfg
                .service_name
                .clone()
                .unwrap_or_else(|| "gilmore".to_string()),
        )
        .with_attributes([KeyValue::new("service.namespace", "gateway")])
        .build();

    let provider = SdkTracerProvider::builder()
        .with_resource(resource)
        .with_batch_exporter(exporter)
        .build();

    Ok(Some(provider))
}

pub async fn metrics_handler(
    axum::extract::State(metrics): axum::extract::State<Arc<MetricsState>>,
) -> Response {
    match metrics.render() {
        Ok(body) => (
            StatusCode::OK,
            [(
                axum::http::header::CONTENT_TYPE,
                TextEncoder::new().format_type().to_string(),
            )],
            body,
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

pub async fn metrics_middleware(
    axum::extract::State(metrics): axum::extract::State<Arc<MetricsState>>,
    req: Request,
    next: Next,
) -> Response {
    let method = req.method().as_str().to_string();
    let route = matched_route(&req).unwrap_or_else(|| req.uri().path().to_string());
    let started = Instant::now();

    metrics.inflight_requests.inc();
    let response = next.run(req).await;
    metrics.inflight_requests.dec();

    let status = response.status().as_u16().to_string();
    let labels = [method.as_str(), route.as_str(), status.as_str()];

    metrics.requests_total.with_label_values(&labels).inc();
    metrics
        .request_duration_seconds
        .with_label_values(&labels)
        .observe(started.elapsed().as_secs_f64());

    response
}

fn matched_route(req: &Request) -> Option<String> {
    req.extensions()
        .get::<axum::extract::MatchedPath>()
        .map(|matched| matched.as_str().to_string())
}

pub fn extract_remote_context(headers: &HeaderMap) -> opentelemetry::Context {
    global::get_text_map_propagator(|propagator| propagator.extract(&HeaderExtractor(headers)))
}

pub fn attach_remote_parent(span: &Span, headers: &HeaderMap) {
    let parent_context = extract_remote_context(headers);

    if parent_context.span().span_context().is_valid() {
        let _ = span.set_parent(parent_context);
    }
}

pub fn inject_trace_context(headers: &mut HeaderMap) {
    let context = Span::current().context();
    global::get_text_map_propagator(|propagator| {
        propagator.inject_context(&context, &mut HeaderInjector(headers));
    });
}

pub fn inject_trace_context_reqwest(headers: &mut reqwest::header::HeaderMap) {
    let mut http_headers = HeaderMap::new();
    inject_trace_context(&mut http_headers);

    for (name, value) in &http_headers {
        if let (Ok(header_name), Ok(header_value)) = (
            reqwest::header::HeaderName::from_bytes(name.as_str().as_bytes()),
            reqwest::header::HeaderValue::from_bytes(value.as_bytes()),
        ) {
            headers.insert(header_name, header_value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{MetricsConfig, ObservabilityConfig};

    #[test]
    fn metrics_path_is_disabled_by_default() {
        let app = AppObservability { metrics: None };
        assert!(app.metrics_path(None).is_none());
    }

    #[test]
    fn metrics_path_uses_configured_value() {
        let cfg = ObservabilityConfig {
            log_level: None,
            log_format: None,
            metrics: Some(MetricsConfig {
                enabled: true,
                path: "/internal/metrics".to_string(),
            }),
            tracing: None,
        };

        let app = AppObservability { metrics: None };
        assert_eq!(
            app.metrics_path(Some(&cfg)).as_deref(),
            Some("/internal/metrics")
        );
    }
}
