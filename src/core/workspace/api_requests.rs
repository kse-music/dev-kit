use crate::api::{Field, Request, RequestOutput, Response, assertions::Verdict, response_bytes};
use anyhow::{Context, Result, ensure};
use base64::{engine::general_purpose::STANDARD, write::EncoderWriter};
use serde::{Deserialize, Serialize, Serializer, de::DeserializeOwned};
use serde_json::ser::Formatter;
use std::{
    io::{self, Write},
    path::PathBuf,
};

const LEGACY_JSON_PREFIX: &[u8] = b"DevKit/API/JSON/1\0";

fn decode<T: DeserializeOwned>(data: &[u8]) -> Result<T> {
    serde_json::from_slice(data).map_err(|_| anyhow::anyhow!("API 数据格式无效"))
}

#[derive(Serialize, Deserialize)]
struct BinaryBody(
    #[serde(
        serialize_with = "serialize_binary",
        deserialize_with = "response_bytes::deserialize"
    )]
    Vec<u8>,
);

struct SnapshotFormatter;

impl Formatter for SnapshotFormatter {
    fn write_byte_array<W: ?Sized + Write>(
        &mut self,
        writer: &mut W,
        value: &[u8],
    ) -> io::Result<()> {
        // The standard base64 alphabet can be written as a JSON string without escaping.
        writer.write_all(b"\"")?;
        let mut encoder = EncoderWriter::new(writer, &STANDARD);
        encoder.write_all(value)?;
        encoder.finish()?.write_all(b"\"")
    }
}

fn serialize_binary<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_bytes(bytes)
}

#[derive(Serialize)]
#[serde(remote = "Response")]
struct SnapshotResponse {
    status: u16,
    status_text: String,
    headers: Vec<(String, String)>,
    #[serde(serialize_with = "serialize_binary")]
    body: std::sync::Arc<[u8]>,
    duration_ms: u64,
    url: String,
    sent_headers: Vec<Field>,
}

fn serialize_output<S: Serializer>(
    output: &RequestOutput,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct ResponseRef<'a>(#[serde(with = "SnapshotResponse")] &'a Response);

    #[derive(Serialize)]
    struct OutputRef<'a> {
        response: Option<ResponseRef<'a>>,
        verdicts: &'a [Verdict],
        error: &'a Option<String>,
    }

    OutputRef {
        response: output.response.as_ref().map(ResponseRef),
        verdicts: &output.verdicts,
        error: &output.error,
    }
    .serialize(serializer)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestDefinition<T> {
    request: T,
    raw_headers: Option<String>,
    body_path: Option<PathBuf>,
    binary_body: Option<BinaryBody>,
    form_paths: Vec<(usize, PathBuf)>,
}

impl<'a> From<&'a Request> for RequestDefinition<&'a Request> {
    fn from(request: &'a Request) -> Self {
        Self {
            request,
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
        }
    }
}

impl RequestDefinition<Request> {
    fn into_request(self, id: &str) -> Result<Request> {
        let mut request = self.request;
        ensure!(request.id == id, "API 请求标识无效");
        request.raw_headers = self.raw_headers;
        request.body.path = self.body_path;
        request.body.binary = self.binary_body.map(|binary| binary.0);
        for (position, path) in self.form_paths {
            request
                .body
                .fields
                .get_mut(position)
                .context("API 请求的表单字段不存在")?
                .path = Some(path);
        }
        Ok(request)
    }
}

fn encode(value: &impl Serialize, body_bytes: usize) -> Result<Vec<u8>> {
    let encoded_body_bytes = base64::encoded_len(body_bytes, true).unwrap_or(0);
    let capacity = if encoded_body_bytes >= 256 * 1024 {
        encoded_body_bytes.saturating_add(4 * 1024)
    } else {
        0
    };
    let mut bytes = Vec::with_capacity(capacity);
    value.serialize(&mut serde_json::Serializer::with_formatter(
        &mut bytes,
        SnapshotFormatter,
    ))?;
    Ok(bytes)
}

fn response_body_len(output: &RequestOutput) -> usize {
    output
        .response
        .as_ref()
        .map_or(0, |response| response.body.len())
}

pub(super) fn encode_request(request: &Request) -> Result<Vec<u8>> {
    encode(
        &RequestDefinition::from(request),
        request.body.binary.as_ref().map_or(0, Vec::len),
    )
}

pub(super) fn decode_request(id: &str, data: Vec<u8>) -> Result<Request> {
    decode::<RequestDefinition<Request>>(&zeroize::Zeroizing::new(data))?.into_request(id)
}

pub(super) fn encode_output(output: &RequestOutput) -> Result<Vec<u8>> {
    #[derive(Serialize)]
    struct SavedOutput<'a>(#[serde(serialize_with = "serialize_output")] &'a RequestOutput);

    encode(&SavedOutput(output), response_body_len(output))
}

pub(super) fn decode_output(data: Vec<u8>) -> Result<RequestOutput> {
    decode(&zeroize::Zeroizing::new(data))
}

pub(super) fn encode_history(request: &Request, output: &RequestOutput) -> Result<Vec<u8>> {
    #[derive(Serialize)]
    struct Snapshot<'a> {
        definition: RequestDefinition<&'a Request>,
        #[serde(serialize_with = "serialize_output")]
        output: &'a RequestOutput,
    }

    encode(
        &Snapshot {
            definition: request.into(),
            output,
        },
        request
            .body
            .binary
            .as_ref()
            .map_or(0, Vec::len)
            .saturating_add(response_body_len(output)),
    )
}

pub(super) fn decode_history(id: &str, data: Vec<u8>) -> Result<(Request, RequestOutput)> {
    if data.starts_with(LEGACY_JSON_PREFIX) {
        let (request, output) = decode_legacy_snapshot(id, data)?;
        return Ok((request, output.context("执行历史快照缺少结果")?));
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Snapshot {
        definition: RequestDefinition<Request>,
        output: RequestOutput,
    }

    let snapshot: Snapshot = decode(&zeroize::Zeroizing::new(data))?;
    Ok((snapshot.definition.into_request(id)?, snapshot.output))
}

pub(super) fn legacy_snapshot_json(data: &[u8]) -> Result<&[u8]> {
    data.strip_prefix(LEGACY_JSON_PREFIX)
        .context("API 快照格式前缀无效")
}

pub(super) fn decode_legacy_snapshot(
    id: &str,
    data: Vec<u8>,
) -> Result<(Request, Option<RequestOutput>)> {
    #[derive(Deserialize)]
    struct LegacySnapshot {
        request: Request,
        raw_headers: Option<String>,
        body_path: Option<PathBuf>,
        binary_body: Option<BinaryBody>,
        form_paths: Vec<(usize, PathBuf)>,
        output: Option<RequestOutput>,
    }
    let bytes = zeroize::Zeroizing::new(data);
    let snapshot: LegacySnapshot = decode(legacy_snapshot_json(&bytes)?)?;
    let definition = RequestDefinition {
        request: snapshot.request,
        raw_headers: snapshot.raw_headers,
        body_path: snapshot.body_path,
        binary_body: snapshot.binary_body,
        form_paths: snapshot.form_paths,
    };
    Ok((definition.into_request(id)?, snapshot.output))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_binary_bodies_match_the_portable_json_representation() {
        let sample: Vec<u8> = (0..=255).collect();
        let mut request = Request::default();
        request.body.binary = Some(sample.clone());
        let response = Response {
            status: 206,
            status_text: "Partial Content".into(),
            headers: vec![("Content-Type".into(), "application/octet-stream".into())],
            body: sample.clone().into(),
            duration_ms: 36,
            url: "https://example.test/synthetic".into(),
            sent_headers: vec![Field::new("Accept", "application/octet-stream")],
        };
        let output = RequestOutput {
            response: Some(response),
            ..Default::default()
        };
        let bytes = encode_history(&request, &output).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        use base64::Engine;
        assert_eq!(json["definition"]["binary_body"], STANDARD.encode(sample));
        assert_eq!(json["output"], serde_json::to_value(&output).unwrap());
        let (restored, restored_output) = decode_history(&request.id, bytes).unwrap();
        assert_eq!(restored.body.binary, request.body.binary);
        assert_eq!(restored_output, output);
    }
}
