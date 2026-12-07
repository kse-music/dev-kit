use crate::api::{Field, Request, RequestOutput, Response, assertions::Verdict, response_bytes};
use anyhow::{Context, Result, ensure};
use base64::{engine::general_purpose::STANDARD, write::EncoderWriter};
use serde::{Deserialize, Serialize, Serializer, de::DeserializeOwned};
use serde_json::ser::Formatter;
use std::{
    io::{self, Read, Write},
    path::PathBuf,
};

pub(super) const PLAIN_JSON_PREFIX: &[u8] = b"DevKit/API/JSON/1\0";

pub(super) fn encode_json(value: &impl Serialize) -> Result<Vec<u8>> {
    let mut bytes = PLAIN_JSON_PREFIX.to_vec();
    serde_json::to_writer(&mut bytes, value)?;
    Ok(bytes)
}

pub(super) fn decode_json<T: DeserializeOwned>(data: Vec<u8>) -> Result<T> {
    let bytes = zeroize::Zeroizing::new(data);
    let json = bytes
        .strip_prefix(PLAIN_JSON_PREFIX)
        .context("API 快照格式前缀无效")?;
    serde_json::from_slice(json).map_err(|_| anyhow::anyhow!("API 快照格式无效"))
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
    output: &Option<RequestOutput>,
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

    output
        .as_ref()
        .map(|output| OutputRef {
            response: output.response.as_ref().map(ResponseRef),
            verdicts: &output.verdicts,
            error: &output.error,
        })
        .serialize(serializer)
}

#[derive(Serialize, Deserialize)]
struct RequestSnapshot {
    request: Request,
    raw_headers: Option<String>,
    body_path: Option<PathBuf>,
    binary_body: Option<BinaryBody>,
    form_paths: Vec<(usize, PathBuf)>,
    #[serde(serialize_with = "serialize_output")]
    output: Option<RequestOutput>,
}

pub(super) fn encode_snapshot(
    request: &Request,
    output: Option<&RequestOutput>,
) -> Result<Vec<u8>> {
    let encoded_body_bytes = [
        request.body.binary.as_ref().map_or(0, Vec::len),
        output
            .and_then(|output| output.response.as_ref())
            .map_or(0, |response| response.body.len()),
    ]
    .into_iter()
    .filter_map(|len| base64::encoded_len(len, true))
    .sum::<usize>();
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
    let capacity = if encoded_body_bytes >= 256 * 1024 {
        encoded_body_bytes.saturating_add(4 * 1024)
    } else {
        PLAIN_JSON_PREFIX.len()
    };
    let mut bytes = Vec::with_capacity(capacity);
    bytes.extend_from_slice(PLAIN_JSON_PREFIX);
    snapshot.serialize(&mut serde_json::Serializer::with_formatter(
        &mut bytes,
        SnapshotFormatter,
    ))?;
    Ok(bytes)
}

pub(super) fn open(id: &str, data: Vec<u8>) -> Result<(Request, Option<RequestOutput>)> {
    let snapshot: RequestSnapshot = decode_json(data)?;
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

pub(super) fn open_request(id: &str, mut blob: impl Read) -> Result<(Request, bool)> {
    // The portable writer appends the output after the complete request definition.
    const OUTPUT: &[u8] = b",\"output\":";
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    let mut offset = 0;
    loop {
        let read = blob.by_ref().take(8192).read_to_end(&mut bytes)?;
        if let Some(index) = bytes[offset..]
            .windows(OUTPUT.len() + 1)
            .position(|part| part.starts_with(OUTPUT))
        {
            let boundary = offset + index + OUTPUT.len();
            if bytes[boundary] == b'{' {
                let mut definition = bytes[..boundary].to_vec();
                definition.extend_from_slice(b"null}");
                if let Ok((request, _)) = open(id, definition) {
                    return Ok((request, true));
                }
            }
        }
        if read < 8192 {
            let (request, output) = open(id, std::mem::take(&mut *bytes))?;
            return Ok((request, output.is_some()));
        }
        offset = bytes.len().saturating_sub(OUTPUT.len());
    }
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
        let bytes = encode_snapshot(&request, Some(&output)).unwrap();
        let json: serde_json::Value =
            serde_json::from_slice(bytes.strip_prefix(PLAIN_JSON_PREFIX).unwrap()).unwrap();
        use base64::Engine;
        assert_eq!(json["binary_body"], STANDARD.encode(sample));
        assert_eq!(json["output"], serde_json::to_value(&output).unwrap());
        let (restored, restored_output) = open(&request.id, bytes).unwrap();
        assert_eq!(restored.body.binary, request.body.binary);
        assert_eq!(restored_output.unwrap(), output);
    }
}
