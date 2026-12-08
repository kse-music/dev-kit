use super::*;
use anyhow::{Context as _, Result};
use reqwest::{Client, StatusCode, header::ACCEPT, redirect::Policy};
use semver::Version;
use serde::Deserialize;

mod update;

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASES_PAGE: &str = "https://github.com/kse-music/devkit-releases/releases";
const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/kse-music/devkit-releases/releases/latest";
const MAX_RELEASE_RESPONSE: usize = 1024 * 1024;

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
        installer: Option<update::Installer>,
    },
}

#[derive(Default)]
pub(super) enum ReleaseInstall {
    #[default]
    Idle,
    Downloading {
        _task: Task<()>,
    },
    Ready {
        package: update::DownloadedInstaller,
        feedback: &'static str,
    },
    Failed,
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    assets: Vec<update::ReleaseAsset>,
}

fn release_status(response: &[u8], current: &Version) -> Result<ReleaseStatus> {
    let GitHubRelease { tag_name, assets } =
        serde_json::from_slice(response).context("GitHub 的发布信息格式无效")?;
    let version = tag_name.strip_prefix('v').context("发布标签缺少 v 前缀")?;
    let version = Version::parse(version).context("发布标签不是有效的版本号")?;
    Ok(if version.cmp_precedence(current).is_gt() {
        ReleaseStatus::Available {
            installer: update::Installer::for_windows(&tag_name, &assets),
            tag: tag_name,
            version,
        }
    } else {
        ReleaseStatus::UpToDate
    })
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

fn build_time() -> Option<String> {
    let timestamp = env!("DEVKIT_BUILD_TIMESTAMP").parse().ok()?;
    let time = chrono::DateTime::from_timestamp(timestamp, 0)?;
    let beijing = chrono::FixedOffset::east_opt(8 * 60 * 60)?;
    Some(
        time.with_timezone(&beijing)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string(),
    )
}

impl Workbench {
    fn check_for_release(&mut self, cx: &mut Context<Self>) {
        if matches!(self.release_check, ReleaseCheck::Checking { .. })
            || matches!(self.release_install, ReleaseInstall::Downloading { .. })
        {
            return;
        }
        self.release_install = ReleaseInstall::Idle;
        self.release_check = match release_job("devkit-release-check", latest_release()) {
            Ok((cancel, result)) => ReleaseCheck::Checking {
                _task: cx.spawn(async move |view, cx| {
                    let _cancel_on_drop = cancel;
                    let result = result.await.context("更新检查线程意外退出").and_then(|r| r);
                    let _ = view.update(cx, |this, cx| {
                        this.release_check = match result {
                            Ok(status) => ReleaseCheck::Finished(status),
                            Err(error) => {
                                log::warn!("检查 DevKit 更新失败: {error:#}");
                                ReleaseCheck::Failed(error.to_string())
                            }
                        };
                        cx.notify();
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

    fn download_and_install_release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.release_install {
            ReleaseInstall::Ready { .. } => return self.launch_release_installer(window, cx),
            ReleaseInstall::Downloading { .. } => return,
            ReleaseInstall::Idle | ReleaseInstall::Failed => {}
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
        let job = release_job("devkit-release-download", async move {
            installer.download(&tag).await
        });
        self.release_install = match job {
            Ok((cancel, result)) => ReleaseInstall::Downloading {
                _task: cx.spawn_in(window, async move |view, cx| {
                    let _cancel_on_drop = cancel;
                    let result = result
                        .await
                        .context("更新下载线程意外退出")
                        .and_then(|result| result);
                    let _ = view.update_in(cx, |this, window, cx| {
                        match result {
                            Ok(package) => {
                                this.release_install = ReleaseInstall::Ready {
                                    package,
                                    feedback: "",
                                };
                                this.launch_release_installer(window, cx);
                            }
                            Err(error) => {
                                log::warn!("下载 DevKit 更新失败: {error:#}");
                                this.release_install = ReleaseInstall::Failed;
                            }
                        }
                        cx.notify();
                    });
                }),
            },
            Err(error) => {
                log::warn!("启动 DevKit 更新下载失败: {error}");
                ReleaseInstall::Failed
            }
        };
        cx.notify();
    }

    fn launch_release_installer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let feedback = if cx.windows().len() > 1 {
            "安装包已校验。请关闭 DevKit 的其他窗口，再点击「安装更新」。"
        } else if self.moving_storage
            || self.api.request_saving(cx)
            || self.api.request_changed()
            || self.api.history_writes.active
            || self.api.history_writes.pending()
            || self.database_writes_pending()
            || self.database_close_edits(cx) != (false, false)
        {
            "安装包已校验。请处理未保存的改动或等待后台写入完成，再点击「安装更新」。"
        } else if !self.flush_before_close_with_prompt(window, cx, false) {
            "安装包已校验。工作区保存失败，处理后可重试安装。"
        } else if let ReleaseInstall::Ready { package, .. } = &mut self.release_install {
            match package.launch(tr("无法打开 DevKit 安装向导。请从发布页手动下载并安装。"))
            {
                Ok(()) => {
                    window.remove_window();
                    return;
                }
                Err(error) => {
                    log::warn!("启动 DevKit 安装向导失败: {error:#}");
                    "无法打开安装向导。请重试，或从发布页手动下载并安装。"
                }
            }
        } else {
            return;
        };
        if let ReleaseInstall::Ready {
            feedback: message, ..
        } = &mut self.release_install
        {
            *message = feedback;
        }
        cx.notify();
    }

    pub(super) fn about_settings(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        static LOGO: std::sync::LazyLock<Arc<Image>> = std::sync::LazyLock::new(|| {
            Arc::new(Image::from_bytes(
                ImageFormat::Ico,
                include_bytes!("../../assets/devkit.ico").to_vec(),
            ))
        });
        let checking = matches!(self.release_check, ReleaseCheck::Checking { .. });
        let downloading = matches!(self.release_install, ReleaseInstall::Downloading { .. });
        let can_install = update::SUPPORTED
            && matches!(
                self.release_check,
                ReleaseCheck::Finished(ReleaseStatus::Available {
                    installer: Some(_),
                    ..
                })
            );
        let install_feedback = match &self.release_install {
            ReleaseInstall::Idle => None,
            ReleaseInstall::Downloading { .. } => Some((
                tr("正在下载并校验安装包，完成后将退出 DevKit 并打开安装向导。").into(),
                false,
            )),
            ReleaseInstall::Ready { feedback, .. } => Some((tr(feedback).into(), false)),
            ReleaseInstall::Failed => Some((
                tr("下载或校验安装包失败。请重试，或从发布页手动下载并安装。").into(),
                true,
            )),
        };
        let feedback = install_feedback.or_else(|| match &self.release_check {
            ReleaseCheck::Idle | ReleaseCheck::Checking { .. } => None,
            ReleaseCheck::Finished(ReleaseStatus::Unpublished) => {
                Some(("尚无公开的正式版本。".into(), false))
            }
            ReleaseCheck::Finished(ReleaseStatus::UpToDate) => {
                Some(("暂无可用更新。".into(), false))
            }
            ReleaseCheck::Finished(ReleaseStatus::Available { version, .. }) => {
                Some((format!("发现新版本 v{version}"), false))
            }
            ReleaseCheck::Failed(message) => Some((format!("检查更新失败（{message}）"), true)),
        });

        settings_cards()
            .child(
                settings_card(p)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(img(LOGO.clone()).size(px(48.)).flex_none())
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        settings_card_title("DevKit"),
                                    )
                                    .child(
                                        div().text_color(p.muted).child(
                                            tr("本地优先的开发者桌面工作台，提供数据处理、文档预览、数据库管理和 API 调试。"),
                                        ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_x_6()
                            .gap_y_2()
                            .border_t_1()
                            .border_color(p.border)
                            .pt_3()
                            .child(about_detail(
                                "settings-about-version",
                                "应用版本",
                                format!("v{APP_VERSION}"),
                                p,
                            ))
                            .when_some(build_time(), |row, time| {
                                row.child(about_detail(
                                    "settings-about-build-time",
                                    "构建时间（北京时间）",
                                    time,
                                    p,
                                ))
                            }),
                    ),
            )
            .child(
                settings_card(p)
                    .child(settings_card_title(tr("软件更新")))
                    .when_some(feedback, |panel, (text, error)| {
                        panel.child(
                            div()
                                .id("settings-about-update-status")
                                .aria_label(text.clone())
                                .test_support()
                                .text_color(if error { Theme::global(cx).danger } else { p.muted })
                                .child(text),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new("settings-about-check")
                                    .small()
                                    .when(!can_install, |button| button.primary())
                                    .icon(Icon::new(assets::IconName::RefreshCw))
                                    .label(tr(if checking { "检查中…" } else { "检查更新" }))
                                    .disabled(checking || downloading)
                                    .on_click(cx.listener(|this, _, _, cx| this.check_for_release(cx))),
                            )
                            .when(can_install && !downloading, |row| {
                                row.child(
                                    Button::new("settings-about-install")
                                        .small()
                                        .primary()
                                        .icon(Icon::new(assets::IconName::Download))
                                        .label(tr(if matches!(self.release_install, ReleaseInstall::Ready { .. }) {
                                            "安装更新"
                                        } else {
                                            "下载并安装"
                                        }))
                                        .on_click(cx.listener(|this, _, window, cx| this.download_and_install_release(window, cx))),
                                )
                            })
                            .when(checking || downloading, |row| {
                                row.child(
                                    Button::new(if checking { "settings-about-cancel-check" } else { "settings-about-cancel-download" })
                                        .small()
                                        .label(tr("取消"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if matches!(this.release_install, ReleaseInstall::Downloading { .. }) {
                                                this.release_install = ReleaseInstall::Idle;
                                            } else {
                                                this.release_check = ReleaseCheck::Idle;
                                            }
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(release_link("settings-about-releases", "发布记录", RELEASES_PAGE.into()))
                            .when_some(
                                match &self.release_check {
                                    ReleaseCheck::Finished(ReleaseStatus::Available { tag, .. }) => {
                                        Some(format!("{RELEASES_PAGE}/tag/{tag}"))
                                    }
                                    _ => None,
                                },
                                |row, release| {
                                    row.child(release_link(
                                        "settings-about-latest-release",
                                        "查看新版本",
                                        release,
                                    ))
                                },
                            ),
                    ),
            )
            .into_any_element()
    }
}

fn about_detail(id: &'static str, label: &'static str, value: String, p: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_size(ui_px(12.))
                .text_color(p.muted)
                .child(tr(label)),
        )
        .child(
            div()
                .id(id)
                .aria_label(value.clone())
                .test_support()
                .font_weight(FontWeight::MEDIUM)
                .child(value),
        )
}

fn release_link(id: &'static str, label: &'static str, url: String) -> Button {
    Button::new(id)
        .small()
        .icon(Icon::new(assets::IconName::ArrowUpRight))
        .label(tr(label))
        .on_click(move |_, _, cx| cx.open_url(&url))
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
                installer: None,
            }
        );
        for tag in ["v1.9.0+build.2", "v1.9.0-rc.1", "v1.8.9"] {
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
