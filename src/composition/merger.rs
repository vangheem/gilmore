use super::{CompositionError, engine::StepResult};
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn step(name: &str, body: Value) -> StepResult {
        StepResult {
            name: name.to_string(),
            body,
        }
    }

    // ── MergeObjects ─────────────────────────────────────────────────────────

    #[test]
    fn merge_objects_combines_fields() {
        let results = vec![
            step("users", json!({"id": "1", "name": "Alice"})),
            step("reviews", json!({"reviews": [{"body": "Great!"}]})),
        ];
        let merged = merge(results, &MergeStrategy::MergeObjects).unwrap();

        assert_eq!(merged["id"], json!("1"));
        assert_eq!(merged["name"], json!("Alice"));
        assert!(merged["reviews"].is_array());
    }

    #[test]
    fn merge_objects_later_step_wins_on_key_conflict() {
        let results = vec![
            step("a", json!({"key": "first"})),
            step("b", json!({"key": "second"})),
        ];
        let merged = merge(results, &MergeStrategy::MergeObjects).unwrap();
        // Later step overwrites earlier
        assert_eq!(merged["key"], json!("second"));
    }

    #[test]
    fn merge_objects_non_object_stored_under_step_name() {
        let results = vec![step("list_step", json!([1, 2, 3]))];
        let merged = merge(results, &MergeStrategy::MergeObjects).unwrap();
        assert_eq!(merged["list_step"], json!([1, 2, 3]));
    }

    #[test]
    fn merge_objects_empty_results_returns_empty_object() {
        let merged = merge(vec![], &MergeStrategy::MergeObjects).unwrap();
        assert_eq!(merged, json!({}));
    }

    // ── Array strategy ────────────────────────────────────────────────────────

    #[test]
    fn merge_array_wraps_each_step_under_its_name() {
        let results = vec![
            step("users", json!({"id": "1"})),
            step("products", json!({"id": "p1"})),
        ];
        let merged = merge(results, &MergeStrategy::Array).unwrap();

        assert_eq!(merged["users"], json!({"id": "1"}));
        assert_eq!(merged["products"], json!({"id": "p1"}));
    }

    #[test]
    fn merge_array_empty_returns_empty_object() {
        let merged = merge(vec![], &MergeStrategy::Array).unwrap();
        assert_eq!(merged, json!({}));
    }

    // ── UseStep strategy ─────────────────────────────────────────────────────

    #[test]
    fn use_step_returns_named_step_body() {
        let results = vec![step("a", json!({"x": 1})), step("b", json!({"y": 2}))];
        let merged = merge(results, &MergeStrategy::UseStep("b".to_string())).unwrap();
        assert_eq!(merged, json!({"y": 2}));
    }

    #[test]
    fn use_step_missing_step_returns_error() {
        let results = vec![step("a", json!({}))];
        let result = merge(results, &MergeStrategy::UseStep("nonexistent".to_string()));
        assert!(matches!(result, Err(CompositionError::MergeFailed(_))));
    }

    #[test]
    fn use_step_empty_results_returns_error() {
        let result = merge(vec![], &MergeStrategy::UseStep("any".to_string()));
        assert!(matches!(result, Err(CompositionError::MergeFailed(_))));
    }
}
