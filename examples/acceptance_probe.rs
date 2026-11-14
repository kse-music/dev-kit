//! Offline acceptance runner. All inputs are synthetic checked-in fixtures.
use anyhow::{Context, Result};
use devkit::{
    catalog::TOOLS,
    documents::Renderer,
    engine::{Engine, Request},
};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let input = PathBuf::from(args.first().context("input fixture path required")?);
    let output = PathBuf::from(args.get(1).context("output path required")?);
    let cases: Vec<Value> = serde_json::from_slice(&fs::read(input)?)?;
    let mut engine = Engine::new();
    let mut renderer = Renderer::new();
    let temp = tempfile::tempdir()?;
    let mut results = Vec::new();
    for (index, case) in cases.iter().enumerate() {
        eprintln!("Checking {}", case["name"]);
        let v = &case["request"];
        let tool = *TOOLS
            .iter()
            .find(|t| Some(t.id()) == v["tool"].as_str())
            .context("unknown tool")?;
        let r = Request {
            tool,
            action: v["action"].as_str().unwrap_or("run").into(),
            input: v["input"].as_str().unwrap_or("").into(),
            secondary: v["secondary"].as_str().unwrap_or("").into(),
            options: serde_json::from_value(v.get("options").cloned().unwrap_or(json!({})))?,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let result = if tool == devkit::catalog::Tool::Mermaid || r.action == "pdf" {
            let directory = args
                .get(2)
                .map(PathBuf::from)
                .unwrap_or_else(|| temp.path().to_path_buf());
            fs::create_dir_all(&directory)?;
            let path = directory.join(format!("{index}.{}", r.action));
            renderer.render(&r, Some(&path), temp.path(), false, cancel)
        } else {
            engine.execute(&r, cancel)
        };
        results.push(match result {
            Ok(out) => json!({"name":case["name"],"ok":true,"output":out}),
            Err(e) => json!({"name":case["name"],"ok":false,"error":format!("{e:#}")}),
        });
    }
    fs::write(output, serde_json::to_vec_pretty(&results)?)?;
    Ok(())
}
