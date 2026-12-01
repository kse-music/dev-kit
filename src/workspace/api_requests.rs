use super::protected::protect;
use crate::api::{Request, RequestOutput, SavedApi, response_bytes};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

const BINDING: &[u8] = b"DevKit/api-request-snapshots/v1";

#[derive(Serialize, Deserialize)]
struct BinaryBody(#[serde(with = "response_bytes")] Vec<u8>);

#[derive(Serialize, Deserialize)]
struct RequestSnapshot {
    request: Request,
    raw_headers: Option<String>,
    body_path: Option<PathBuf>,
    binary_body: Option<BinaryBody>,
    form_paths: Vec<(usize, PathBuf)>,
    output: Option<RequestOutput>,
}

pub(super) fn seal(path: &Path, api: &SavedApi, redacted: &SavedApi) -> Result<Option<String>> {
    let mut snapshots = Vec::new();
    for (request, clean) in api.requests.iter().zip(&redacted.requests) {
        let output = api.request_outputs.get(&request.id);
        if request == clean && output.is_none() {
            continue;
        }
        snapshots.push(RequestSnapshot {
            request: request.clone(),
            raw_headers: request.raw_headers.clone(),
            body_path: request.body.path.clone(),
            binary_body: request.body.binary.clone().map(BinaryBody),
            form_paths: request
                .body
                .fields
                .iter()
                .enumerate()
                .filter_map(|(index, field)| field.path.clone().map(|path| (index, path)))
                .collect(),
            output: output.map(|output| output.as_ref().clone()),
        });
    }
    if snapshots.is_empty() {
        return Ok(None);
    }
    let data = serde_json::to_vec(&snapshots).context("序列化请求快照失败")?;
    Ok(Some(STANDARD.encode(protect(path, data, BINDING, true)?)))
}

pub(super) fn open(path: &Path, api: &mut SavedApi, encoded: &str) -> Result<()> {
    let data = STANDARD.decode(encoded).context("请求快照编码无效")?;
    let data = protect(path, data, BINDING, false)?;
    let snapshots: Vec<RequestSnapshot> =
        serde_json::from_slice(&data).map_err(|_| anyhow::anyhow!("请求快照格式无效"))?;
    for snapshot in snapshots {
        let mut request = snapshot.request;
        let saved = api
            .requests
            .iter_mut()
            .find(|saved| saved.id == request.id)
            .context("请求快照对应的请求不存在")?;
        request.raw_headers = snapshot.raw_headers;
        request.body.path = snapshot.body_path;
        request.body.binary = snapshot.binary_body.map(|binary| binary.0);
        for (index, path) in snapshot.form_paths {
            let field = request
                .body
                .fields
                .get_mut(index)
                .context("请求快照的表单字段不存在")?;
            field.path = Some(path);
        }
        if let Some(output) = snapshot.output {
            ensure!(
                api.request_outputs
                    .insert(request.id.clone(), Arc::new(output))
                    .is_none(),
                "请求快照重复"
            );
        }
        *saved = request;
    }
    Ok(())
}
