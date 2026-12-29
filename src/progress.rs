//! What the pipeline is doing right now, so the app can show it while you wait.
//!
//! One job runs at a time (it's a single-user desktop app), so this is a small shared record:
//! the planned stages, which one is current, and when each started. The UI polls it.

use serde_json::{json, Map, Value};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

static STATE: Mutex<Option<Map<String, Value>>> = Mutex::new(None);

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn active(s: &Map<String, Value>) -> bool {
    s.get("active").and_then(Value::as_bool).unwrap_or(false)
}

/// stages: (key, label) in the order they'll run.
pub fn start(stages: &[(&str, String)]) {
    let t = now();
    let stages: Vec<Value> = stages.iter().map(|(k, l)| json!({"key": k, "label": l})).collect();
    let v = json!({"active": true, "started": t, "current": null, "done": [], "note": "", "stages": stages, "stage_started": t});
    *STATE.lock().unwrap() = v.as_object().cloned();
}

pub fn stage(key: &str) {
    let mut guard = STATE.lock().unwrap();
    let Some(s) = guard.as_mut().filter(|s| active(s)) else { return };
    if let Some(cur) = s.get("current").and_then(Value::as_str).map(String::from) {
        if cur != key {
            if let Some(Value::Array(done)) = s.get_mut("done") {
                done.push(json!(cur));
            }
        }
    }
    s.insert("current".into(), json!(key));
    s.insert("note".into(), json!(""));
    s.insert("stage_started".into(), json!(now()));
}

/// The application being built, so the app can show its replay live.
pub fn set_app(name: &str) {
    if let Some(s) = STATE.lock().unwrap().as_mut().filter(|s| active(s)) {
        s.insert("app".into(), json!(name));
    }
}

pub fn note(text: &str) {
    if let Some(s) = STATE.lock().unwrap().as_mut().filter(|s| active(s)) {
        s.insert("note".into(), json!(text));
    }
}

/// A planned stage that won't run (e.g. no revision was needed).
pub fn skip(key: &str) {
    if let Some(s) = STATE.lock().unwrap().as_mut().filter(|s| active(s)) {
        let skipped = s.entry("skipped").or_insert_with(|| json!([]));
        if let Value::Array(a) = skipped {
            a.push(json!(key));
        }
    }
}

pub fn finish() {
    if let Some(s) = STATE.lock().unwrap().as_mut() {
        s.insert("active".into(), json!(false));
    }
}

pub fn snapshot() -> Value {
    let mut s = STATE.lock().unwrap().clone().unwrap_or_else(|| json!({"active": false}).as_object().cloned().unwrap());
    if active(&s) {
        let t = now();
        let started = s.get("started").and_then(Value::as_f64).unwrap_or(t);
        let stage_started = s.get("stage_started").and_then(Value::as_f64).unwrap_or(t);
        s.insert("elapsed".into(), json!((t - started).round() as i64));
        s.insert("stage_elapsed".into(), json!((t - stage_started).round() as i64));
    }
    Value::Object(s)
}
