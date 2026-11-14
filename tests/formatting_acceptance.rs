use devkit::{
    catalog::Tool,
    engine::{Engine, Request},
    workspace::Draft,
};
use serde_json::Value;
use std::sync::{Arc, atomic::AtomicBool};

#[test]
fn original_html_acceptance_120_cases() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/formatting-acceptance.json")).unwrap();
    // These 33 layouts were checked against the original output in an actual
    // HTML DOM: elements, attributes, text, pre/textarea and embedded contents.
    let layouts: Value =
        serde_json::from_str(include_str!("fixtures/native-html-layout.json")).unwrap();
    let mut engine = Engine::new();
    for case in cases {
        let v = &case["request"];
        let name = case["name"].as_str().unwrap();
        assert_eq!(v["tool"], "html", "{name}: expected an HTML fixture");
        let mut draft = Draft::new(Tool::Html);
        draft.input = v["input"].as_str().unwrap().into();
        draft.options.extend(
            serde_json::from_value::<std::collections::BTreeMap<String, String>>(
                v["options"].clone(),
            )
            .unwrap(),
        );
        let request = Request::from_draft(&draft, v["action"].as_str().unwrap());
        let result = engine.execute(&request, Arc::new(AtomicBool::new(false)));
        if case["expected"]["error"].is_string() {
            assert!(result.is_err(), "{name}: invalid source must fail");
            continue;
        }
        let text = result.unwrap_or_else(|e| panic!("{name}: {e:#}")).text;
        let expected = layouts
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_else(|| case["expected"]["text"].as_str().unwrap());
        assert_eq!(text, expected, "{name}");
        let mut again = request.clone();
        again.input = text.clone();
        assert_eq!(
            engine
                .execute(&again, Arc::new(AtomicBool::new(false)))
                .unwrap()
                .text,
            text,
            "{name}: formatting must be stable"
        );
    }
}
