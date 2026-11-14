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
fn captured_legacy_behaviors() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("fixtures/legacy.json")).unwrap();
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
            "html" => {
                for needle in ["color: red", "const x", ">中文</p>"] {
                    if !output.text.contains(needle) {
                        failures.push(format!("{name}: missing {needle:?}: {}", output.text));
                    }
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
                if output.replace_input
                    != case["expected"]["replaceInput"].as_bool().unwrap_or(false)
                {
                    failures.push(format!("{name}: replace input differs"));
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
fn sm2_roundtrip_both_modes_and_tamper_detection() {
    let mut engine = Engine::new();
    let mut d = Draft::new(Tool::Sm2);
    let pair = engine
        .execute(
            &Request::from_draft(&d, "keypair"),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    d.options.extend(pair.options);
    d.input = "Rust 原生 SM2 🌍".into();
    for mode in ["0", "1"] {
        d.options.insert("mode".into(), mode.into());
        let encrypted = engine
            .execute(
                &Request::from_draft(&d, "encrypt"),
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
        d.secondary = encrypted.text;
        let decrypted = engine
            .execute(
                &Request::from_draft(&d, "decrypt"),
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
        assert_eq!(decrypted.text, d.input);
        let last = d.secondary.pop().unwrap();
        d.secondary.push(if last == '0' { '1' } else { '0' });
        assert!(
            engine
                .execute(
                    &Request::from_draft(&d, "decrypt"),
                    Arc::new(AtomicBool::new(false))
                )
                .is_err()
        );
    }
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
