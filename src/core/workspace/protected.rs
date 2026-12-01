use anyhow::{Context, Result};
use std::path::Path;

#[cfg(unix)]
use anyhow::ensure;

#[cfg(windows)]
pub(crate) fn protect(_: &Path, data: Vec<u8>, binding: &[u8], seal: bool) -> Result<Vec<u8>> {
    let data = zeroize::Zeroizing::new(data);
    crate::dpapi::transform(&data, binding, seal).context(if seal {
        "Windows 无法加密本地数据"
    } else {
        "当前 Windows 账户无法读取本地加密数据"
    })
}

#[cfg(unix)]
pub(crate) fn protect(
    path: &Path,
    mut data: Vec<u8>,
    binding: &[u8],
    seal: bool,
) -> Result<Vec<u8>> {
    use rand::{RngCore, rngs::OsRng};
    use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};

    let key = workspace_key(path, seal)?;
    let key = LessSafeKey::new(
        UnboundKey::new(&CHACHA20_POLY1305, &key)
            .map_err(|_| anyhow::anyhow!("本地加密数据密钥无效"))?,
    );
    let aad = Aad::from(binding);
    if seal {
        let mut nonce = [0u8; NONCE_LEN];
        OsRng
            .try_fill_bytes(&mut nonce)
            .context("生成本地加密数据随机数失败")?;
        key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), aad, &mut data)
            .map_err(|_| anyhow::anyhow!("加密本地加密数据失败"))?;
        data.extend_from_slice(&nonce);
    } else {
        let offset = data
            .len()
            .checked_sub(NONCE_LEN)
            .context("本地加密数据长度无效")?;
        let nonce = Nonce::try_assume_unique_for_key(&data[offset..])
            .map_err(|_| anyhow::anyhow!("本地加密数据随机数无效"))?;
        data.truncate(offset);
        let len = key
            .open_in_place(nonce, aad, &mut data)
            .map_err(|_| anyhow::anyhow!("解密本地加密数据失败"))?
            .len();
        data.truncate(len);
    }
    Ok(data)
}

#[cfg(unix)]
pub(super) fn workspace_key(workspace: &Path, create: bool) -> Result<[u8; 32]> {
    use rand::{RngCore, rngs::OsRng};
    use std::{
        fs::File,
        io::{ErrorKind, Read, Write},
        os::unix::fs::PermissionsExt,
    };

    let path = workspace.with_file_name("workspace.key");
    let mut file = match File::open(&path) {
        Err(error) if create && error.kind() == ErrorKind::NotFound => {
            let mut key = [0u8; 32];
            OsRng
                .try_fill_bytes(&mut key)
                .context("生成本地加密数据密钥失败")?;
            let directory = path.parent().context("密钥路径无效")?;
            std::fs::create_dir_all(directory).context("创建密钥目录失败")?;
            let mut temp = tempfile::NamedTempFile::new_in(directory)?;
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
    .context("打开本地加密数据密钥失败")?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.len() == 32 && metadata.permissions().mode() & 0o077 == 0,
        "本地加密数据密钥格式或权限无效"
    );
    let mut key = [0u8; 32];
    file.read_exact(&mut key)
        .context("读取本地加密数据密钥失败")?;
    Ok(key)
}
