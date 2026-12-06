use devkit::{
    catalog::TOOLS,
    catalog::Tool,
    engine::{Engine, Request},
    workspace::Draft,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{Arc, atomic::AtomicBool},
};
fn request(v: &Value) -> Request {
    Request {
        tool: *TOOLS
            .iter()
            .find(|t| t.id() == v["tool"].as_str().unwrap())
            .unwrap(),
        action: v["action"].as_str().unwrap().into(),
        input: v["input"].as_str().unwrap().into(),
        secondary: v["secondary"].as_str().unwrap().into(),
        options: serde_json::from_value::<BTreeMap<String, String>>(v["options"].clone()).unwrap(),
    }
}
#[test]
fn native_tool_input_and_output() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/native-tools.json")).unwrap();
    let mut engine = Engine::new();
    let mut failures = Vec::new();
    for case in &cases {
        let r = request(&case["request"]);
        let name = case["name"].as_str().unwrap();
        let mode = case["comparison"].as_str().unwrap();
        let result = engine.execute(&r, Arc::new(AtomicBool::new(false)));
        if mode == "error" {
            if result.is_ok() {
                failures.push(format!("{name}: expected failure"));
            }
            continue;
        }
        let output = match result {
            Ok(o) => o,
            Err(e) => {
                failures.push(format!("{name}: {e:#}"));
                continue;
            }
        };
        let expected = case["expected"]["text"].as_str().unwrap();
        match mode {
            "config" => {
                let mut d = Draft::new(Tool::Config);
                d.input = output.text.clone();
                d.options.insert("from".into(), r.option("to").into());
                d.options.insert("to".into(), "json".into());
                match engine.execute(
                    &Request::from_draft(&d, "convert"),
                    Arc::new(AtomicBool::new(false)),
                ) {
                    Ok(back) => {
                        if serde_json::from_str::<Value>(&back.text).unwrap()
                            != serde_json::from_str::<Value>(&r.input).unwrap()
                        {
                            failures.push(format!("{name}: configuration round trip differs"));
                        }
                    }
                    Err(e) => failures.push(format!("{name}: roundtrip {e:#}")),
                }
            }
            "diff" => {
                if output.text != expected {
                    failures.push(format!("{name}: diff text differs"));
                }
                let actual = &output.details["rows"];
                let expected = &case["expected"]["details"]["rows"];
                if actual != expected {
                    failures.push(format!(
                        "{name}: diff structure differs\nnew={actual}\nold={expected}"
                    ));
                }
            }
            _ => {
                if output.text != expected {
                    failures.push(format!(
                        "{name}: output differs\nnew={}\nold={expected}",
                        output.text
                    ));
                }
                if let Some(details) = case["expected"].get("details") {
                    if &output.details != details {
                        failures.push(format!("{name}: details differ"));
                    }
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures across {} cases:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n\n")
    );
}
#[test]
fn json_workbench_rejects_unknown_actions() {
    let mut draft = Draft::new(Tool::Json);
    draft.input = "{}".into();
    let error = Engine::new()
        .execute(
            &Request::from_draft(&draft, "unknown"),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap_err();
    assert_eq!(error.to_string(), "不支持的 JSON 操作：unknown");
}

#[test]
fn json_format_preserves_numeric_semantics_and_property_order() {
    let mut draft = Draft::new(Tool::Json);
    draft.input = r#"{"01":1e21,"4294967295":1e-7,"2":{"3":-0,"1":1e999},"0":9007199254740993,"4294967294":-1e999,"+1":1e-6}"#.into();
    let result = Engine::new()
        .execute(
            &Request::from_draft(&draft, "format"),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert_eq!(
        result.text,
        r#"{
  "0": 9007199254740992,
  "2": {
    "1": null,
    "3": 0
  },
  "4294967294": null,
  "01": 1e+21,
  "4294967295": 1e-7,
  "+1": 0.000001
}"#
    );
}

#[test]
fn diff_keeps_extended_latin_word_boundaries() {
    let mut d = Draft::new(Tool::Diff);
    d.input = "ḁold".into();
    d.secondary = "ḁnew".into();
    let result = Engine::new()
        .execute(
            &Request::from_draft(&d, "compare"),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert_eq!(
        result.details["rows"][0]["leftParts"],
        serde_json::json!([{"value":"ḁold","changed":true}])
    );
    assert_eq!(
        result.details["rows"][0]["rightParts"],
        serde_json::json!([{"value":"ḁnew","changed":true}])
    );
}
