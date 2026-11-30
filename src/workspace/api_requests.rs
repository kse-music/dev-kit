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
    Ok(Some(STANDARD.encode(protect(path, data, true)?)))
}

pub(super) fn open(path: &Path, api: &mut SavedApi, encoded: &str) -> Result<()> {
    let data = STANDARD.decode(encoded).context("请求快照编码无效")?;
    let data = protect(path, data, false)?;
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

#[cfg(windows)]
fn protect(_: &Path, data: Vec<u8>, seal: bool) -> Result<Vec<u8>> {
    crate::dpapi::transform(&data, BINDING, seal).context(if seal {
        "Windows 无法加密请求快照"
    } else {
        "当前 Windows 账户无法读取请求快照"
    })
}

#[cfg(unix)]
fn protect(path: &Path, mut data: Vec<u8>, seal: bool) -> Result<Vec<u8>> {
    use rand::{RngCore, rngs::OsRng};
    use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};

    let key = workspace_key(path, seal)?;
    let key = LessSafeKey::new(
        UnboundKey::new(&CHACHA20_POLY1305, &key)
            .map_err(|_| anyhow::anyhow!("请求快照密钥无效"))?,
    );
    let aad = Aad::from(BINDING);
    if seal {
        let mut nonce = [0u8; NONCE_LEN];
        OsRng
            .try_fill_bytes(&mut nonce)
            .context("生成请求快照随机数失败")?;
        key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), aad, &mut data)
            .map_err(|_| anyhow::anyhow!("加密请求快照失败"))?;
        data.extend_from_slice(&nonce);
    } else {
        let offset = data
            .len()
            .checked_sub(NONCE_LEN)
            .context("请求快照长度无效")?;
        let nonce = Nonce::try_assume_unique_for_key(&data[offset..])
            .map_err(|_| anyhow::anyhow!("请求快照随机数无效"))?;
        data.truncate(offset);
        let len = key
            .open_in_place(nonce, aad, &mut data)
            .map_err(|_| anyhow::anyhow!("解密请求快照失败"))?
            .len();
        data.truncate(len);
    }
    Ok(data)
}

#[cfg(unix)]
fn workspace_key(workspace: &Path, create: bool) -> Result<[u8; 32]> {
    use rand::{RngCore, rngs::OsRng};
    use std::{
        fs::File,
        io::{ErrorKind, Read, Write},
        os::unix::fs::PermissionsExt,
    };

    let mut path = workspace.as_os_str().to_owned();
    path.push(".api-key");
    let path = PathBuf::from(path);
    let mut file = match File::open(&path) {
        Err(error) if create && error.kind() == ErrorKind::NotFound => {
            let mut key = [0u8; 32];
            OsRng
                .try_fill_bytes(&mut key)
                .context("生成请求快照密钥失败")?;
            let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("密钥路径无效")?)?;
            temp.write_all(&key)?;
            temp.as_file().sync_all()?;
            match temp.persist_noclobber(&path) {
                Ok(_) => return Ok(key),
                Err(error) if error.error.kind() == ErrorKind::AlreadyExists => File::open(&path),
                Err(error) => Err(error.error),
            }
        }
        result => result,
    }
    .context("打开请求快照密钥失败")?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.len() == 32 && metadata.permissions().mode() & 0o077 == 0,
        "请求快照密钥格式或权限无效"
    );
    let mut key = [0u8; 32];
    file.read_exact(&mut key).context("读取请求快照密钥失败")?;
    Ok(key)
}
