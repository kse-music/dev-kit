use super::protected::protect;
use crate::api::{Request, RequestOutput, response_bytes};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fmt,
    path::{Path, PathBuf},
};

pub(super) const PLAIN_JSON_PREFIX: &[u8] = b"DevKit/API/JSON/1\0";

pub(super) fn encode_json(value: &impl Serialize) -> Result<Vec<u8>> {
    let mut bytes = PLAIN_JSON_PREFIX.to_vec();
    serde_json::to_writer(&mut bytes, value)?;
    Ok(bytes)
}

pub(super) fn decode_json<T: DeserializeOwned>(
    path: &Path,
    binding: &str,
    data: Vec<u8>,
) -> Result<T> {
    let (bytes, offset) = if data.starts_with(PLAIN_JSON_PREFIX) {
        (data, PLAIN_JSON_PREFIX.len())
    } else {
        (
            protect(path, data, binding.as_bytes(), false).context(SnapshotDecryptionFailed)?,
            0,
        )
    };
    let bytes = zeroize::Zeroizing::new(bytes);
    serde_json::from_slice(&bytes[offset..]).map_err(|_| anyhow::anyhow!("API 快照格式无效"))
}

#[derive(Debug)]
pub(super) struct SnapshotDecryptionFailed;

impl fmt::Display for SnapshotDecryptionFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("无法解密请求快照")
    }
}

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

pub(super) fn encode_snapshot(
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
    encode_json(&snapshot)
}

pub(super) fn open(
    path: &Path,
    key: SnapshotKey<'_>,
    id: &str,
    data: Vec<u8>,
) -> Result<(Request, Option<RequestOutput>)> {
    let snapshot: RequestSnapshot = decode_json(path, &key.binding(), data)?;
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
