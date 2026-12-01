use super::*;
use anyhow::bail;
use reqwest::{Client, Response, Url};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::Write;

const CLAUDE: &str = "https://downloads.claude.ai/claude-code-releases";

fn allowed(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && match url.host_str() {
            Some("api.github.com") => url.path().starts_with("/repos/openai/codex/releases/"),
            Some("github.com") => url.path().starts_with("/openai/codex/releases/"),
            Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com") => true,
            Some("downloads.claude.ai") => url.path().starts_with("/claude-code-releases/"),
            Some("storage.googleapis.com") => url.path().starts_with("/claude-code-dist-"),
            _ => false,
        }
}

async fn fetch(client: &Client, url: &str, binary: bool) -> Result<Response> {
    let url = Url::parse(url).context("官方下载安装地址无效")?;
    ensure!(allowed(&url), "官方下载安装地址无效");
    let mut request = client.get(url);
    if binary {
        request = request.header(reqwest::header::ACCEPT, "application/octet-stream");
    }
    let response = request
        .send()
        .await
        .map_err(reqwest::Error::without_url)
        .context("连接 CLI 官方下载源失败")?;
    ensure!(
        response.status().is_success(),
        "CLI 官方下载源返回 HTTP {}",
        response.status().as_u16()
    );
    Ok(response)
}

async fn metadata(client: &Client, url: &str) -> Result<Vec<u8>> {
    let mut response = fetch(client, url, false).await?;
    let mut data = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)?
    {
        ensure!(
            data.len() + chunk.len() <= 2 * 1024 * 1024,
            "官方发行清单超过限制"
        );
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

struct Artifact {
    url: String,
    sha256: String,
    size: u64,
}

async fn artifact(client: &Client, source: Source) -> Result<Artifact> {
    let arm = cfg!(target_arch = "aarch64");
    let missing = "官方发行清单缺少适用的 CLI 或 SHA-256";
    let (url, digest, size) = match source {
        Source::Codex => {
            let release: Value = serde_json::from_slice(
                &metadata(
                    client,
                    "https://api.github.com/repos/openai/codex/releases/latest",
                )
                .await?,
            )?;
            let arch = if arm { "aarch64" } else { "x86_64" };
            let name = format!("codex-{arch}-pc-windows-msvc.exe");
            let asset = release["assets"]
                .as_array()
                .and_then(|assets| assets.iter().find(|asset| asset["name"] == name))
                .context(missing)?;
            let id = asset["id"]
                .as_u64()
                .filter(|id| *id != 0)
                .context(missing)?;
            (
                format!("https://api.github.com/repos/openai/codex/releases/assets/{id}"),
                asset["digest"]
                    .as_str()
                    .and_then(|digest| digest.strip_prefix("sha256:"))
                    .context(missing)?
                    .into(),
                asset["size"].as_u64().context(missing)?,
            )
        }
        Source::Claude => {
            let latest = metadata(client, &format!("{CLAUDE}/latest")).await?;
            let version = std::str::from_utf8(&latest)?.trim();
            ensure!(semver::Version::parse(version).is_ok(), "官方 CLI 版本无效");
            let manifest: Value = serde_json::from_slice(
                &metadata(client, &format!("{CLAUDE}/{version}/manifest.json")).await?,
            )?;
            let platform = if arm { "win32-arm64" } else { "win32-x64" };
            let entry = &manifest["platforms"][platform];
            ensure!(
                manifest["version"] == version && entry["binary"] == "claude.exe",
                "官方发行清单与版本不符"
            );
            (
                format!("{CLAUDE}/{version}/{platform}/claude.exe"),
                entry["checksum"].as_str().context(missing)?.into(),
                entry["size"].as_u64().context(missing)?,
            )
        }
    };
    let sha256: String = digest;
    ensure!(
        sha256.len() == 64
            && sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
            && (1..=512 * 1024 * 1024).contains(&size),
        "官方 CLI 大小或校验值无效"
    );
    Ok(Artifact { url, sha256, size })
}

pub(super) async fn install(source: Source, root: &Path) -> Result<()> {
    let target = root.join(source.directory());
    if target.join(source.binary()).is_file() {
        return Ok(());
    }
    std::fs::create_dir_all(&target).context("创建本地 CLI 目录失败")?;
    let client = Client::builder()
        .user_agent("DevKit CLI Installer")
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() < 5 && allowed(attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()?;
    let artifact = artifact(&client, source).await?;
    let mut response = fetch(&client, &artifact.url, true).await?;
    let mut stage =
        tempfile::NamedTempFile::new_in(&target).context("创建 CLI 下载临时文件失败")?;
    let mut digest = Sha256::new();
    let mut size = 0;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)
        .context("下载 CLI 失败")?
    {
        size += chunk.len() as u64;
        ensure!(size <= artifact.size, "下载文件超过官方声明大小");
        stage.write_all(&chunk).context("写入 CLI 下载文件失败")?;
        digest.update(&chunk);
    }
    if size != artifact.size
        || !format!("{:x}", digest.finalize()).eq_ignore_ascii_case(&artifact.sha256)
    {
        bail!("CLI 文件大小或 SHA-256 校验失败");
    }
    stage.as_file().sync_all()?;
    stage
        .persist_noclobber(target.join(source.binary()))
        .map_err(|error| error.error)
        .context("保存已校验的本地 CLI 失败")?;
    Ok(())
}
