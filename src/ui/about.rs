use super::*;
use anyhow::{Context as _, Result};
use reqwest::{Client, StatusCode, header::ACCEPT, redirect::Policy};
use semver::Version;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

mod update;
mod views;

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASES_PAGE: &str = "https://github.com/kse-music/devkit-releases/releases";
const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/kse-music/devkit-releases/releases/latest";
const MAX_RELEASE_RESPONSE: usize = 1024 * 1024;
const MAX_RELEASE_NOTES: usize = 64 * 1024;

#[derive(Default)]
pub(super) enum ReleaseCheck {
    #[default]
    Idle,
    Checking {
        _task: Task<()>,
    },
    Finished(ReleaseStatus),
    Failed(String),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ReleaseStatus {
    Unpublished,
    UpToDate,
    Available {
        tag: String,
        version: Version,
        notes: String,
        installer: Option<update::Installer>,
    },
}

#[derive(Default)]
pub(super) enum ReleaseInstall {
    #[default]
    Idle,
    Downloading {
        percent: u8,
        _task: Task<()>,
    },
    Ready {
        package: update::DownloadedInstaller,
        feedback: &'static str,
    },
    Failed,
}

#[derive(Default)]
pub(super) struct ReleaseSettings {
    executable: Option<PathBuf>,
    preferences: UpdatePreferences,
    error: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UpdatePreferences {
    auto_check: bool,
    last_checked_at: Option<chrono::DateTime<chrono::Utc>>,
    ignored_version: Option<String>,
}

impl Default for UpdatePreferences {
    fn default() -> Self {
        Self {
            auto_check: true,
            last_checked_at: None,
            ignored_version: None,
        }
    }
}

impl UpdatePreferences {
    fn path(store: &Store) -> PathBuf {
        store.config_directory().join("software-updates.json")
    }

    fn load(store: &Store) -> Result<Self> {
        match std::fs::read(Self::path(store)) {
            Ok(bytes) => serde_json::from_slice(&bytes).context("更新设置格式无效"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).context("读取更新设置失败"),
        }
    }

    fn save(&self, store: &Store) -> Result<()> {
        let directory = store.config_directory();
        std::fs::create_dir_all(directory)?;
        let file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(file.as_file(), self)?;
        file.as_file().sync_all()?;
        file.persist(Self::path(store))
            .map_err(|error| error.error)?;
        Ok(())
    }
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    body: Option<String>,
    #[serde(default)]
    assets: Vec<update::ReleaseAsset>,
}

fn release_status(response: &[u8], current: &Version) -> Result<ReleaseStatus> {
    let GitHubRelease {
        tag_name,
        body,
        assets,
    } = serde_json::from_slice(response).context("GitHub 的发布信息格式无效")?;
    let version = tag_name.strip_prefix('v').context("发布标签缺少 v 前缀")?;
    let version = Version::parse(version).context("发布标签不是有效的版本号")?;
    Ok(
        if version.pre.is_empty() && version.cmp_precedence(current).is_gt() {
            ReleaseStatus::Available {
                installer: update::Installer::for_windows(&tag_name, &assets),
                tag: tag_name,
                version,
                notes: views::release_notes_html(&body.unwrap_or_default()),
            }
        } else {
            ReleaseStatus::UpToDate
        },
    )
}

async fn fetch_release(client: &Client, endpoint: &str) -> Result<ReleaseStatus> {
    let mut response = client
        .get(endpoint)
        .header(ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .context("无法连接 GitHub")?;
    let status = response.status();
    if status == StatusCode::NOT_FOUND {
        return Ok(ReleaseStatus::Unpublished);
    }
    anyhow::ensure!(status.is_success(), "GitHub 返回 HTTP {}", status.as_u16());
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.context("读取 GitHub 发布信息失败")? {
        anyhow::ensure!(
            body.len() + chunk.len() <= MAX_RELEASE_RESPONSE,
            "发布信息超过大小限制"
        );
        body.extend_from_slice(&chunk);
    }
    let current = Version::parse(APP_VERSION).context("当前应用版本无效")?;
    release_status(&body, &current)
}

async fn latest_release() -> Result<ReleaseStatus> {
    let client = Client::builder()
        .user_agent(concat!("DevKit/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(8))
        .https_only(true)
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .context("创建更新检查客户端失败")?;
    fetch_release(&client, LATEST_RELEASE_API).await
}

type ReleaseJob<T> = (oneshot::Sender<()>, oneshot::Receiver<Result<T>>);

fn release_job<T: Send + 'static>(
    name: &str,
    operation: impl Future<Output = Result<T>> + Send + 'static,
) -> std::io::Result<ReleaseJob<T>> {
    let (cancel, cancelled) = oneshot::channel();
    let (reply, result) = oneshot::channel();
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .context("启动软件更新后台任务失败")
                .and_then(|runtime| {
                    runtime.block_on(async {
                        tokio::select! {
                            result = operation => result,
                            _ = cancelled => anyhow::bail!("软件更新已取消"),
                        }
                    })
                });
            let _ = reply.send(result);
        })?;
    Ok((cancel, result))
}

impl Workbench {
    pub(super) fn initialize_release_updates(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.release_settings.executable = update::installed_executable();
        if self.release_settings.executable.is_none() {
            return;
        }
        match UpdatePreferences::load(&self.store) {
            Ok(preferences) => self.release_settings.preferences = preferences,
            Err(error) => {
                log::warn!("读取 DevKit 更新设置失败: {error:#}");
                self.release_settings.error = Some("无法读取更新设置。");
                return;
            }
        }
        if self.release_settings.preferences.auto_check {
            let timer = cx.background_executor().timer(Duration::from_secs(3));
            cx.spawn_in(window, async move |view, cx| {
                timer.await;
                let _ = view.update_in(cx, |this, window, cx| {
                    if this.release_settings.preferences.auto_check
                        && matches!(this.release_check, ReleaseCheck::Idle)
                    {
                        this.check_for_release(true, window, cx);
                    }
                });
            })
            .detach();
        }
    }

    fn save_update_preferences(&mut self, preferences: UpdatePreferences) -> bool {
        match preferences.save(&self.store) {
            Ok(()) => {
                self.release_settings.preferences = preferences;
                self.release_settings.error = None;
                true
            }
            Err(error) => {
                log::warn!("保存 DevKit 更新设置失败: {error:#}");
                self.release_settings.error = Some("无法保存更新设置。");
                false
            }
        }
    }

    fn check_for_release(&mut self, automatic: bool, window: &Window, cx: &mut Context<Self>) {
        if matches!(self.release_check, ReleaseCheck::Checking { .. })
            || matches!(
                self.release_install,
                ReleaseInstall::Downloading { .. } | ReleaseInstall::Ready { .. }
            )
        {
            return;
        }
        self.release_install = ReleaseInstall::Idle;
        self.release_check = match release_job("devkit-release-check", latest_release()) {
            Ok((cancel, result)) => ReleaseCheck::Checking {
                _task: cx.spawn_in(window, async move |view, cx| {
                    let _cancel_on_drop = cancel;
                    let result = result.await.context("更新检查线程意外退出").and_then(|r| r);
                    let _ = view.update_in(cx, |this, window, cx| {
                        this.finish_release_check(result, automatic, window, cx);
                    });
                }),
            },
            Err(error) => {
                log::warn!("启动 DevKit 更新检查线程失败: {error}");
                ReleaseCheck::Failed("启动更新检查失败".into())
            }
        };
        cx.notify();
    }

    fn finish_release_check(
        &mut self,
        result: Result<ReleaseStatus>,
        automatic: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut show_notice = false;
        self.release_check = match result {
            Ok(status) => {
                if self.release_settings.executable.is_some()
                    && self.release_settings.error.is_none()
                {
                    let mut preferences = self.release_settings.preferences.clone();
                    preferences.last_checked_at = Some(chrono::Utc::now());
                    self.save_update_preferences(preferences);
                }
                show_notice = automatic
                    && matches!(&status, ReleaseStatus::Available { tag, installer: Some(_), .. }
                    if self.release_settings.preferences.ignored_version.as_ref() != Some(tag));
                ReleaseCheck::Finished(status)
            }
            Err(error) => {
                log::warn!("检查 DevKit 更新失败: {error:#}");
                ReleaseCheck::Failed(error.to_string())
            }
        };
        if show_notice {
            self.open_update_notice(window, cx);
        }
        cx.notify();
    }

    fn download_release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.release_settings.executable.is_none()
            || !matches!(
                self.release_install,
                ReleaseInstall::Idle | ReleaseInstall::Failed
            )
        {
            return;
        }
        let ReleaseCheck::Finished(ReleaseStatus::Available {
            tag,
            installer: Some(installer),
            ..
        }) = &self.release_check
        else {
            return;
        };
        let (tag, installer) = (tag.clone(), installer.clone());
        let (progress, mut updates) = watch::channel(0u8);
        let job = release_job("devkit-release-download", async move {
            installer
                .download(&tag, |percent| {
                    progress.send_if_modified(|last| {
                        let changed = *last != percent;
                        *last = percent;
                        changed
                    });
                })
                .await
        });
        self.release_install = match job {
            Ok((cancel, mut result)) => ReleaseInstall::Downloading {
                percent: 0,
                _task: cx.spawn_in(window, async move |view, cx| {
                    let _cancel_on_drop = cancel;
                    let result = loop {
                        tokio::select! {
                            biased;
                            result = &mut result => break result.context("更新下载线程意外退出").and_then(|result| result),
                            Ok(()) = updates.changed() => {
                                let latest = *updates.borrow_and_update();
                                let _ = view.update_in(cx, |this, window, cx| {
                                    if let ReleaseInstall::Downloading { percent, .. } = &mut this.release_install {
                                        *percent = latest;
                                        window.refresh();
                                        cx.notify();
                                    }
                                });
                            }
                        }
                    };
                    let _ = view.update_in(cx, |this, window, cx| {
                        this.release_install = match result {
                            Ok(package) => ReleaseInstall::Ready { package, feedback: "" },
                            Err(error) => {
                                log::warn!("下载 DevKit 更新失败: {error:#}");
                                ReleaseInstall::Failed
                            }
                        };
                        window.refresh();
                        cx.notify();
                    });
                }),
            },
            Err(error) => {
                log::warn!("启动 DevKit 更新下载失败: {error}");
                ReleaseInstall::Failed
            }
        };
        window.refresh();
        cx.notify();
    }

    fn cancel_release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.release_install, ReleaseInstall::Downloading { .. }) {
            self.release_install = ReleaseInstall::Idle;
        } else if matches!(self.release_check, ReleaseCheck::Checking { .. }) {
            self.release_check = ReleaseCheck::Idle;
        }
        window.refresh();
        cx.notify();
    }

    fn confirm_release_install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.release_install, ReleaseInstall::Ready { .. }) {
            return;
        }
        let answer = dialogs::confirm(
            tr("安装更新并重启？"),
            tr("DevKit 将保存工作区并退出。安装完成后会自动打开新版。"),
            Some("取消"),
            "安装并重启",
            window,
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            if answer.await == Ok(true) {
                let _ = view.update_in(cx, |this, window, cx| {
                    this.launch_release_installer(window, cx);
                });
            }
        })
        .detach();
    }

    fn launch_release_installer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.release_settings.executable.is_none() {
            return;
        }
        if let Some(feedback) = self.install_blocker(cx) {
            self.set_install_feedback(feedback, window, cx);
            return;
        }
        self.save_before_exit(window, cx, |this, result, window, cx| {
            let feedback = if let Err(error) = result {
                this.status = format!("关闭前保存工作区失败：{error:#}");
                this.status_error = true;
                if error.is::<SaveConflict>() {
                    this.offer_workspace_recovery(window, cx);
                }
                "安装包已校验。工作区保存失败，处理后可重试安装。"
            } else if this.saves.queued_draft() {
                "安装包已校验。请处理未保存的改动或等待后台写入完成，再点击「安装并重启」。"
            } else if let Some(feedback) = this.install_blocker(cx) {
                feedback
            } else {
                let (Some(executable), ReleaseInstall::Ready { package, .. }) =
                    (&this.release_settings.executable, &mut this.release_install)
                else {
                    return;
                };
                match package.launch(
                    executable,
                    tr("DevKit 更新失败。请重新打开应用后重试，或从发布页手动下载并安装。"),
                ) {
                    Ok(()) => {
                        window.remove_window();
                        return;
                    }
                    Err(error) => {
                        log::warn!("启动 DevKit 安装向导失败: {error:#}");
                        "无法打开安装向导。请重试，或从发布页手动下载并安装。"
                    }
                }
            };
            this.set_install_feedback(feedback, window, cx);
        });
    }

    fn install_blocker(&self, cx: &App) -> Option<&'static str> {
        if cx.windows().len() > 1 {
            Some("安装包已校验。请关闭 DevKit 的其他窗口，再点击「安装并重启」。")
        } else if self.saves.busy()
            || self.saves.recovery.is_some()
            || self.api.request_changed()
            || self.api.history_writes.active
            || self.api.history_writes.pending()
            || self.database.submitting()
            || self.database.unsaved_edits(cx) != (false, false)
        {
            Some("安装包已校验。请处理未保存的改动或等待后台写入完成，再点击「安装并重启」。")
        } else {
            None
        }
    }

    fn set_install_feedback(
        &mut self,
        feedback: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let ReleaseInstall::Ready {
            feedback: message, ..
        } = &mut self.release_install
        {
            *message = feedback;
        }
        window.refresh();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{ReleaseStatus, fetch_release, release_status};
    use reqwest::Client;
    use semver::Version;
    use std::time::Duration;
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    #[test]
    fn compares_release_tags_by_semver_precedence() {
        let current = Version::parse("1.9.0").unwrap();
        let latest = release_status(br#"{"tag_name":"v1.10.0"}"#, &current).unwrap();
        assert_eq!(
            latest,
            ReleaseStatus::Available {
                tag: "v1.10.0".into(),
                version: Version::parse("1.10.0").unwrap(),
                notes: String::new(),
                installer: None,
            }
        );
        for tag in ["v1.9.0+build.2", "v1.10.0-rc.1", "v1.8.9"] {
            let body = serde_json::json!({ "tag_name": tag }).to_string();
            assert_eq!(
                release_status(body.as_bytes(), &current).unwrap(),
                ReleaseStatus::UpToDate,
            );
        }
        assert!(release_status(br#"{"tag_name":"1.10.0"}"#, &current).is_err());
        assert!(release_status(br#"{"tag_name":"devkit/nightly"}"#, &current).is_err());
        assert!(release_status(br#"{"tag":"v1.10.0"}"#, &current).is_err());
    }

    #[test]
    fn release_notes_render_markdown_without_loading_remote_content() {
        let html = super::views::release_notes_html(
            "- **Updated**\n- [Details](https://example.test/notes)\n- ![Preview](https://example.test/image.png)\n- <img src=https://example.test/raw.png>\n- [Unsafe](file:///c:/settings.ini)",
        );
        assert!(html.contains("<strong>Updated</strong>"));
        assert!(html.contains("href=\"https://example.test/notes\""));
        assert!(html.contains("<li>Preview</li>"));
        assert!(html.contains("&lt;img"));
        assert!(!html.contains("<img "));
        assert!(!html.contains("href=\"file:"));
    }

    #[tokio::test]
    async fn fetch_reports_public_release_empty_repository_and_http_failure() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/releases/latest", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            for (status, body) in [
                ("200 OK", r#"{"tag_name":"v999.0.0"}"#),
                ("404 Not Found", ""),
                ("403 Forbidden", ""),
            ] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = BufReader::new(&mut stream).lines();
                assert_eq!(
                    request.next_line().await.unwrap().unwrap(),
                    "GET /releases/latest HTTP/1.1"
                );
                while request
                    .next_line()
                    .await
                    .unwrap()
                    .is_some_and(|line| !line.is_empty())
                {}
                let response = format!(
                    "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        assert!(matches!(
            fetch_release(&client, &endpoint).await.unwrap(),
            ReleaseStatus::Available { tag, .. } if tag == "v999.0.0"
        ));
        assert_eq!(
            fetch_release(&client, &endpoint).await.unwrap(),
            ReleaseStatus::Unpublished
        );
        assert_eq!(
            fetch_release(&client, &endpoint)
                .await
                .unwrap_err()
                .to_string(),
            "GitHub 返回 HTTP 403"
        );
        server.await.unwrap();
    }
}
