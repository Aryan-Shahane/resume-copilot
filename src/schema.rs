//! JSON schemas for the models' replies, in the strict form structured outputs expect:
//! every property required, no extra properties.

use serde_json::{json, Value};

fn obj(props: &[(&str, Value)]) -> Value {
    let mut properties = serde_json::Map::new();
    for (k, v) in props {
        properties.insert((*k).into(), v.clone());
    }
    let required: Vec<&str> = props.iter().map(|(k, _)| *k).collect();
    json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false})
}

fn string() -> Value {
    json!({"type": "string"})
}

fn array(items: Value) -> Value {
    json!({"type": "array", "items": items})
}

fn strings() -> Value {
    array(string())
}

pub fn compose_output() -> Value {
    obj(&[
        (
            "requirements",
            array(obj(&[
                ("text", string()),
                ("importance", json!({"type": "string", "enum": ["essential", "preferred"]})),
                ("supported_by", strings()),
            ])),
        ),
        (
            "sections",
            array(obj(&[
                ("section_id", string()),
                (
                    "entries",
                    array(obj(&[
                        ("entry_id", string()),
                        ("reason", string()),
                        ("bullets", array(obj(&[("text", string()), ("evidence", strings())]))),
                    ])),
                ),
            ])),
        ),
        ("skills", array(obj(&[("label", string()), ("items", strings())]))),
        ("notes", string()),
    ])
}

pub fn chat_turn() -> Value {
    obj(&[("reply", string()), ("changed", json!({"type": "boolean"})), ("output", compose_output())])
}

pub fn practices() -> Value {
    obj(&[("practices", strings()), ("notes", string())])
}

pub fn outreach() -> Value {
    obj(&[("subject", string()), ("message", string())])
}

pub fn review() -> Value {
    obj(&[
        ("requirements", at_most(strings(), 8)),
        ("missed_requirements", at_most(strings(), 3)),
        ("unshown_strengths", at_most(strings(), 3)),
        ("issues", at_most(array(obj(&[("where", string()), ("problem", string()), ("suggestion", string())])), 3)),
        ("verdict", string()),
    ])
}

/// Keep the review brief: a cap on a list's length.
fn at_most(mut list: Value, n: u64) -> Value {
    list["maxItems"] = json!(n);
    list
}

/// Gemini's schema dialect: the same shape without `additionalProperties`.
pub fn for_gemini(schema: &Value) -> Value {
    match schema {
        Value::Object(m) => Value::Object(
            m.iter().filter(|(k, _)| k.as_str() != "additionalProperties").map(|(k, v)| (k.clone(), for_gemini(v))).collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(for_gemini).collect()),
        other => other.clone(),
    }
}
