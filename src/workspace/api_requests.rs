use super::protected::protect;
use crate::api::{Request, RequestOutput, response_bytes};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub(super) enum SnapshotKey<'a> {
    Request(&'a str),
    History(&'a str),
}
impl SnapshotKey<'_> {
    fn binding(&self) -> String {
        match self {
            Self::Request(id) => format!("DevKit/api-request/{id}"),
            Self::History(id) => format!("DevKit/api-history/{id}"),
        }
    }
}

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

pub(super) fn seal(
    path: &Path,
    key: SnapshotKey<'_>,
    request: &Request,
    output: Option<&RequestOutput>,
) -> Result<Vec<u8>> {
    let snapshot = RequestSnapshot {
        request: request.clone(),
        raw_headers: request.raw_headers.clone(),
        body_path: request.body.path.clone(),
        binary_body: request.body.binary.clone().map(BinaryBody),
        form_paths: request
            .body
            .fields
            .iter()
            .enumerate()
            .filter_map(|(position, field)| Some((position, field.path.clone()?)))
            .collect(),
        output: output.cloned(),
    };
    protect(
        path,
        serde_json::to_vec(&snapshot)?,
        key.binding().as_bytes(),
        true,
    )
}

pub(super) fn open(
    path: &Path,
    key: SnapshotKey<'_>,
    id: &str,
    ciphertext: Vec<u8>,
) -> Result<(Request, Option<RequestOutput>)> {
    let bytes =
        zeroize::Zeroizing::new(protect(path, ciphertext, key.binding().as_bytes(), false)?);
    let snapshot: RequestSnapshot =
        serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("请求快照格式无效"))?;
    let mut request = snapshot.request;
    ensure!(request.id == id, "请求快照标识无效");
    request.raw_headers = snapshot.raw_headers;
    request.body.path = snapshot.body_path;
    request.body.binary = snapshot.binary_body.map(|binary| binary.0);
    for (position, path) in snapshot.form_paths {
        request
            .body
            .fields
            .get_mut(position)
            .context("请求快照的表单字段不存在")?
            .path = Some(path);
    }
    Ok((request, snapshot.output))
}
