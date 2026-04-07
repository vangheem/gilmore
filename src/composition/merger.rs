use super::{engine::StepResult, CompositionError};
use crate::config::MergeStrategy;
use serde_json::{Map, Value};

/// Merge step results according to the configured strategy.
pub fn merge(
    results: Vec<StepResult>,
    strategy: &MergeStrategy,
) -> Result<Value, CompositionError> {
    match strategy {
        MergeStrategy::MergeObjects => merge_objects(results),
        MergeStrategy::Array => Ok(merge_array(results)),
        MergeStrategy::UseStep(name) => use_step(results, name),
    }
}

/// Deep-merge all JSON objects.  Non-object values are placed under their step name.
fn merge_objects(results: Vec<StepResult>) -> Result<Value, CompositionError> {
    let mut merged = Map::new();
    for StepResult { name, body } in results {
        match body {
            Value::Object(map) => {
                for (k, v) in map {
                    merged.insert(k, v);
                }
            }
            other => {
                merged.insert(name, other);
            }
        }
    }
    Ok(Value::Object(merged))
}

/// Wrap results as `{ "step_name": <body>, ... }`.
fn merge_array(results: Vec<StepResult>) -> Value {
    let map: Map<String, Value> = results.into_iter().map(|r| (r.name, r.body)).collect();
    Value::Object(map)
}

/// Return the body of the named step only.
fn use_step(results: Vec<StepResult>, name: &str) -> Result<Value, CompositionError> {
    results
        .into_iter()
        .find(|r| r.name == name)
        .map(|r| r.body)
        .ok_or_else(|| CompositionError::MergeFailed(format!("step '{name}' not found in results")))
}
