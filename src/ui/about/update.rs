use anyhow::{Context, Result, ensure};
use reqwest::{Client, Response, redirect::Policy};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{fs::File, io::Write, path::PathBuf, time::Duration};
use tempfile::TempDir;

const MAX_INSTALLER_SIZE: u64 = 512 * 1024 * 1024;
const MAX_CHECKSUM_SIZE: usize = 64 * 1024;
const CHECKSUM_FILE: &str = "SHA256SUMS";

#[cfg(all(windows, target_arch = "x86_64"))]
pub(super) fn installed_executable() -> Option<PathBuf> {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};

    if cfg!(debug_assertions) {
        return None;
    }
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\DevKit")
        .ok()?;
    let directory = PathBuf::from(key.get_value::<String, _>("InstallLocation").ok()?);
    if !directory.is_absolute() || !directory.join("uninstall.exe").is_file() {
        return None;
    }
    let executable = directory.join("devkit.exe");
    (executable.canonicalize().ok()? == std::env::current_exe().ok()?.canonicalize().ok()?)
        .then_some(executable)
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
pub(super) fn installed_executable() -> Option<PathBuf> {
    None
}

#[derive(Deserialize)]
pub(super) struct ReleaseAsset {
    name: String,
    size: u64,
    digest: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Installer {
    name: String,
    size: u64,
    digest: Option<[u8; 32]>,
}

fn sha256(value: &str) -> Option<[u8; 32]> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(value, &mut bytes).ok()?;
    Some(bytes)
}

impl Installer {
    pub(super) fn for_windows(tag: &str, assets: &[ReleaseAsset]) -> Option<Self> {
        let name = format!("DevKit-{tag}-windows-x64-setup.exe");
        let asset = assets.iter().find(|asset| asset.name == name)?;
        let digest = asset
            .digest
            .as_deref()
            .and_then(|digest| digest.strip_prefix("sha256:"))
            .and_then(sha256);
        let has_manifest = assets.iter().any(|asset| {
            asset.name == CHECKSUM_FILE && (1..=MAX_CHECKSUM_SIZE as u64).contains(&asset.size)
        });
        ((1..=MAX_INSTALLER_SIZE).contains(&asset.size) && (digest.is_some() || has_manifest))
            .then_some(Self {
                name,
                size: asset.size,
                digest,
            })
    }

    pub(super) async fn download(
        &self,
        tag: &str,
        progress: impl FnMut(u8) + Send,
    ) -> Result<DownloadedInstaller> {
        let client = Client::builder()
            .user_agent(concat!("DevKit/", env!("CARGO_PKG_VERSION")))
            .https_only(true)
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .timeout(Duration::from_secs(10 * 60))
            .retry(reqwest::retry::never())
            .redirect(Policy::custom(|attempt| {
                let url = attempt.url();
                if attempt.previous().len() < 5
                    && url.scheme() == "https"
                    && url.port_or_known_default() == Some(443)
                    && url.username().is_empty()
                    && url.password().is_none()
                    && matches!(
                        url.host_str(),
                        Some(
                            "release-assets.githubusercontent.com"
                                | "objects.githubusercontent.com"
                        )
                    )
                {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .build()
            .context("创建更新下载客户端失败")?;
        self.download_from(
            &client,
            &format!("{}/download/{tag}", super::RELEASES_PAGE),
            progress,
        )
        .await
    }

    async fn download_from(
        &self,
        client: &Client,
        release: &str,
        mut progress: impl FnMut(u8),
    ) -> Result<DownloadedInstaller> {
        let expected = match self.digest {
            Some(digest) => digest,
            None => self.manifest_digest(client, release).await?,
        };
        let mut response = fetch(client, release, &self.name).await?;
        let directory = tempfile::Builder::new()
            .prefix("devkit-update-")
            .tempdir()
            .context("创建更新临时目录失败")?;
        let path = directory.path().join(&self.name);
        let mut file = File::create_new(&path).context("创建临时安装包失败")?;
        let mut received = 0;
        let mut digest = Sha256::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(reqwest::Error::without_url)?
        {
            received += chunk.len() as u64;
            ensure!(received <= self.size, "下载的安装包大小与发布信息不符");
            file.write_all(&chunk).context("写入临时安装包失败")?;
            digest.update(&chunk);
            progress((received * 100 / self.size) as u8);
        }
        ensure!(received == self.size, "下载的安装包大小与发布信息不符");
        ensure!(digest.finalize()[..] == expected, "安装包 SHA-256 校验失败");
        Ok(DownloadedInstaller { path, directory })
    }

    async fn manifest_digest(&self, client: &Client, release: &str) -> Result<[u8; 32]> {
        let mut response = fetch(client, release, CHECKSUM_FILE).await?;
        let mut manifest = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(reqwest::Error::without_url)?
        {
            ensure!(
                manifest.len() + chunk.len() <= MAX_CHECKSUM_SIZE,
                "校验清单超过大小限制"
            );
            manifest.extend_from_slice(&chunk);
        }
        let manifest = std::str::from_utf8(&manifest).context("校验清单格式无效")?;
        let mut matching = manifest.lines().filter_map(|line| {
            let (digest, name) = line.split_once(' ')?;
            (name.strip_prefix([' ', '*'])? == self.name).then_some(digest)
        });
        let digest = matching
            .next()
            .and_then(sha256)
            .context("校验清单缺少有效的安装包 SHA-256")?;
        ensure!(matching.next().is_none(), "校验清单含有重复的安装包条目");
        Ok(digest)
    }
}

async fn fetch(client: &Client, release: &str, name: &str) -> Result<Response> {
    let response = client
        .get(format!("{release}/{name}"))
        .send()
        .await
        .map_err(reqwest::Error::without_url)
        .context("无法从 GitHub 下载更新")?;
    ensure!(
        response.status().is_success(),
        "GitHub 下载返回 HTTP {}",
        response.status().as_u16()
    );
    Ok(response)
}

pub(in crate::ui) struct DownloadedInstaller {
    #[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
    path: std::path::PathBuf,
    #[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
    directory: TempDir,
}

impl DownloadedInstaller {
    #[cfg(target_os = "windows")]
    pub(super) fn launch(
        &mut self,
        executable: &std::path::Path,
        error_message: &str,
    ) -> Result<()> {
        use std::{
            os::windows::process::CommandExt,
            path::PathBuf,
            process::{Command, Stdio},
        };

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let powershell =
            PathBuf::from(std::env::var_os("SystemRoot").context("无法定位 Windows 系统目录")?)
                .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        Command::new(powershell)
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                include_str!("install_windows.ps1"),
            ])
            .env("DEVKIT_UPDATE_INSTALLER", &self.path)
            .env("DEVKIT_UPDATE_EXECUTABLE", executable)
            .env("DEVKIT_UPDATE_PARENT_PID", std::process::id().to_string())
            .env("DEVKIT_UPDATE_LAUNCH_ERROR", error_message)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .context("启动更新安装向导失败")?;
        self.directory.disable_cleanup(true);
        Ok(())
    }

    #[cfg(not(target_os = "windows"))]
    pub(super) fn launch(&mut self, _: &std::path::Path, _: &str) -> Result<()> {
        anyhow::bail!("此平台不支持运行 Windows 安装程序")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    const TAG: &str = "v999.0.0";
    const NAME: &str = "DevKit-v999.0.0-windows-x64-setup.exe";

    fn candidate() -> super::super::ReleaseStatus {
        let release = serde_json::json!({"tag_name": TAG, "body": "- **Improved**",
            "assets": [{"name": NAME, "size": 1, "digest": format!("sha256:{}", "00".repeat(32))}]
        });
        let version = semver::Version::parse(env!("CARGO_PKG_VERSION")).unwrap();
        super::super::release_status(release.to_string().as_bytes(), &version).unwrap()
    }

    #[tokio::test]
    async fn verified_download_requires_matching_size_and_checksum() {
        let bytes = b"synthetic installer!";
        let digest = Sha256::digest(bytes);
        let manifest = format!("{digest:x}  {NAME}\n");
        let installer = Installer::for_windows(
            TAG,
            &[
                ReleaseAsset {
                    name: NAME.into(),
                    size: bytes.len() as u64,
                    digest: None,
                },
                ReleaseAsset {
                    name: CHECKSUM_FILE.into(),
                    size: manifest.len() as u64,
                    digest: None,
                },
            ],
        )
        .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!(
            "http://{}/releases/download/{TAG}",
            listener.local_addr().unwrap()
        );
        let routes = [
            (CHECKSUM_FILE, manifest.as_bytes().to_vec()),
            (NAME, bytes.to_vec()),
            (NAME, vec![0; bytes.len()]),
            (NAME, bytes[..5].to_vec()),
        ];
        let (first_chunk, mut wait_for_progress) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            for (index, (name, body)) in routes.into_iter().enumerate() {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut lines = BufReader::new(&mut stream).lines();
                assert_eq!(
                    lines.next_line().await.unwrap().unwrap(),
                    format!("GET /releases/download/{TAG}/{name} HTTP/1.1")
                );
                while lines
                    .next_line()
                    .await
                    .unwrap()
                    .is_some_and(|line| !line.is_empty())
                {}
                let header = format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                );
                stream.write_all(header.as_bytes()).await.unwrap();
                if index == 1 {
                    let (first, second) = body.split_at(body.len() / 2);
                    stream.write_all(first).await.unwrap();
                    (&mut wait_for_progress).await.unwrap();
                    stream.write_all(second).await.unwrap();
                } else {
                    stream.write_all(&body).await.unwrap();
                }
            }
        });
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let mut first_chunk = Some(first_chunk);
        let mut progress = Vec::new();
        let package = installer
            .download_from(&client, &base, |percent| {
                progress.push(percent);
                if percent == 50 {
                    first_chunk.take().unwrap().send(()).unwrap();
                }
            })
            .await
            .unwrap();
        assert_eq!(progress, [50, 100]);
        assert_eq!(std::fs::read(&package.path).unwrap(), bytes);
        let directory = package.directory.path().to_owned();
        drop(package);
        assert!(!directory.exists());

        let installer = Installer {
            digest: Some(digest.into()),
            ..installer
        };
        for message in ["安装包 SHA-256 校验失败", "下载的安装包大小与发布信息不符"]
        {
            let result = installer.download_from(&client, &base, |_| {}).await;
            assert_eq!(result.err().unwrap().to_string(), message);
        }
        server.await.unwrap();
    }

    #[gpui_kit::test]
    fn update_actions_allow_cancelling_and_wait_for_workspace_writes(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use super::super::{ReleaseCheck, ReleaseInstall};
        use crate::ui::{Module, SettingsCategory, Workspace, test_support::Harness};
        use gpui_kit::test::TestWindowExt;

        let h = Harness::with_workspace(cx, Workspace::default());
        h.click(cx, ("module", Module::Settings as usize));
        h.click(cx, ("settings-category", SettingsCategory::About as usize));
        h.update(cx, |view, window, cx| {
            assert!(window.try_find("settings-about-install").is_none());
            view.release_check = ReleaseCheck::Finished(candidate());
            view.release_settings.executable = Some(PathBuf::from("fixture/devkit.exe"));
            cx.notify();
        });
        h.settle(cx);
        h.update(cx, |view, window, cx| {
            assert_eq!(
                window.find("settings-about-install").label(),
                Some("下载更新")
            );
            view.release_install = ReleaseInstall::Downloading {
                percent: 43,
                _task: cx.spawn(async |_, _| std::future::pending().await),
            };
            cx.notify();
        });
        h.update(cx, |_, window, _| {
            assert_eq!(
                window.find("settings-about-percent").label(),
                Some("已下载 43%")
            );
        });
        h.click(cx, "settings-about-cancel-download");
        h.update(cx, |view, window, cx| {
            assert!(matches!(view.release_install, ReleaseInstall::Idle));
            assert_eq!(
                window.find("settings-about-install").label(),
                Some("下载更新")
            );
            let directory = tempfile::tempdir().unwrap();
            view.release_install = ReleaseInstall::Ready {
                package: DownloadedInstaller {
                    path: directory.path().join(NAME),
                    directory,
                },
                feedback: "",
            };
            cx.notify();
        });
        h.update(cx, |view, window, _| {
            assert_eq!(
                window.find("settings-about-install").label(),
                Some("安装并重启")
            );
            assert!(matches!(
                view.release_install,
                ReleaseInstall::Ready { feedback: "", .. }
            ));
            assert!(window.try_find("confirm-action").is_none());
        });
        h.click(cx, "settings-about-install");
        h.click(cx, "confirm-cancel");
        h.update(cx, |view, _, _| {
            assert!(matches!(
                view.release_install,
                ReleaseInstall::Ready { feedback: "", .. }
            ));
        });
        h.click(cx, "settings-about-install");
        h.update(cx, |view, _, _| {
            view.saves.write = Some(crate::ui::WorkspaceWrite::Move);
        });
        h.answer_confirmation(cx, "安装并重启");
        cx.run_until_parked();
        h.update(cx, |view, window, _| {
            view.saves.write = None;
            assert_eq!(
                window.find("settings-about-install").label(),
                Some("安装并重启")
            );
            let ReleaseInstall::Ready { feedback, .. } = view.release_install else {
                panic!("the verified installer should remain available");
            };
            assert!(feedback.contains("后台写入"));
        });
    }

    #[gpui_kit::test]
    fn automatic_update_notice_tracks_progress_and_can_skip_the_version(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use super::super::{ReleaseCheck, ReleaseInstall, UpdatePreferences};
        use crate::ui::{Workspace, test_support::Harness};
        use gpui_kit::test::TestWindowExt;

        let h = Harness::with_workspace(cx, Workspace::default());
        h.update(cx, |view, window, cx| {
            assert!(UpdatePreferences::load(&view.store).unwrap().auto_check);
            view.release_settings.executable = Some(PathBuf::from("fixture/devkit.exe"));
            view.finish_release_check(Ok(candidate()), true, window, cx);
        });
        h.update(cx, |view, window, cx| {
            assert_eq!(
                window.find("update-notice-action").label(),
                Some("下载更新")
            );
            view.release_install = ReleaseInstall::Downloading {
                percent: 67,
                _task: cx.spawn(async |_, _| std::future::pending().await),
            };
            window.refresh();
            cx.notify();
        });
        h.update(cx, |_, window, _| {
            assert_eq!(
                window.find("update-notice-percent").label(),
                Some("已下载 67%")
            );
        });
        h.click(cx, "update-notice-cancel");
        h.click(cx, "update-notice-ignore");
        h.update(cx, |view, window, cx| {
            let settings = UpdatePreferences::load(&view.store).unwrap();
            assert_eq!(settings.ignored_version.as_deref(), Some(TAG));
            assert!(settings.last_checked_at.is_some());
            view.finish_release_check(Ok(candidate()), true, window, cx);
            assert!(matches!(view.release_check, ReleaseCheck::Finished(_)));
        });
        h.update(cx, |_, window, _| {
            assert!(window.try_find("update-notice-action").is_none());
        });
    }
}
