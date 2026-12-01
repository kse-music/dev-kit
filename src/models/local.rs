use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

#[cfg(windows)]
mod installer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Codex,
    Claude,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn installed_cli_is_not_started_until_authorized() {
        let folder = tempfile::tempdir().unwrap();
        let source = Source::Codex;
        let target = folder.path().join(source.directory());
        std::fs::create_dir(&target).unwrap();
        std::fs::write(
            target.join(source.binary()),
            b"Synthetic non-executable fixture",
        )
        .unwrap();
        assert_eq!(
            source
                .status(folder.path(), Authorization::default())
                .await
                .unwrap(),
            Status::Unauthorized
        );
        assert!(
            source
                .login_command(folder.path())
                .unwrap()
                .ends_with(" login")
        );
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Authorization {
    pub codex: bool,
    pub claude: bool,
}

impl Authorization {
    pub fn allows(self, source: Source) -> bool {
        match source {
            Source::Codex => self.codex,
            Source::Claude => self.claude,
        }
    }

    pub fn set(&mut self, source: Source, value: bool) {
        match source {
            Source::Codex => self.codex = value,
            Source::Claude => self.claude = value,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Missing,
    Unauthorized,
    NeedsLogin,
    Ready,
}

impl Source {
    pub const ALL: [Self; 2] = [Self::Codex, Self::Claude];

    pub fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
        }
    }

    pub fn install_supported(self) -> bool {
        cfg!(all(
            windows,
            any(target_arch = "x86_64", target_arch = "aarch64")
        ))
    }

    fn binary(self) -> &'static str {
        match (self, cfg!(windows)) {
            (Self::Codex, true) => "codex.exe",
            (Self::Codex, false) => "codex",
            (Self::Claude, true) => "claude.exe",
            (Self::Claude, false) => "claude",
        }
    }

    fn directory(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude-code",
        }
    }

    pub fn manual_setup_url(self) -> &'static str {
        match self {
            Self::Codex => "https://developers.openai.com/codex/cli/",
            Self::Claude => "https://code.claude.com/docs/en/setup",
        }
    }

    pub async fn install(self, root: &Path) -> Result<()> {
        ensure!(self.install_supported(), "此平台需手动安装 CLI");
        #[cfg(windows)]
        {
            installer::install(self, root).await
        }
        #[cfg(not(windows))]
        {
            let _ = root;
            unreachable!()
        }
    }

    fn candidates(self, directory: &Path) -> Vec<PathBuf> {
        let mut paths = vec![directory.join(self.binary())];
        if cfg!(windows) {
            let (arch, platform) = if cfg!(target_arch = "aarch64") {
                ("aarch64", "arm64")
            } else {
                ("x86_64", "x64")
            };
            match self {
                Self::Codex => {
                    let package = directory.join("node_modules/@openai/codex");
                    let vendor = format!("vendor/{arch}-pc-windows-msvc/codex/codex.exe");
                    let native = format!("node_modules/@openai/codex-win32-{platform}");
                    paths.extend([
                        package.join(&vendor),
                        package.join(&native).join(&vendor),
                        directory.join(&native).join(&vendor),
                    ]);
                }
                Self::Claude => {
                    let package = directory.join("node_modules/@anthropic-ai/claude-code");
                    paths.push(package.join("bin/claude.exe"));
                    paths.push(package.join(format!(
                        "node_modules/@anthropic-ai/claude-code-win32-{platform}/claude.exe"
                    )));
                }
            }
        }
        paths
    }

    fn find(self, root: &Path) -> Result<Option<PathBuf>> {
        let mut directories: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|path| std::env::split_paths(&path).collect())
            .unwrap_or_default();
        if let Some(home) = directories::BaseDirs::new() {
            directories.push(home.home_dir().join(".local/bin"));
            directories.push(home.home_dir().join(".cargo/bin"));
        }
        let found = directories
            .iter()
            .filter(|path| path.is_absolute())
            .flat_map(|path| self.candidates(path))
            .chain([root.join(self.directory()).join(self.binary())])
            .find(|path| path.is_file());
        found
            .map(|path| path.canonicalize().context("无法定位本地 CLI 程序"))
            .transpose()
    }

    pub fn login_command(self, root: &Path) -> Result<String> {
        let executable = self.find(root)?.context("未找到本地 CLI")?;
        let path = executable.to_str().context("本地 CLI 路径无法显示")?;
        let args = match self {
            Self::Codex => "login",
            Self::Claude => "auth login",
        };
        Ok(if cfg!(windows) {
            // Canonical Windows paths may use the verbatim prefix.
            let path = path.strip_prefix(r"\\?\").unwrap_or(path);
            format!("& '{}' {args}", path.replace('\'', "''"))
        } else {
            format!("'{}' {args}", path.replace('\'', "'\\''"))
        })
    }

    pub async fn status(self, root: &Path, authorization: Authorization) -> Result<Status> {
        let Some(executable) = self.find(root)? else {
            return Ok(Status::Missing);
        };
        if !authorization.allows(self) {
            return Ok(Status::Unauthorized);
        }
        let directory = tempfile::tempdir().context("无法创建 CLI 检测目录")?;
        let mut command = tokio::process::Command::new(executable);
        command
            .current_dir(directory.path())
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let ready = match self {
            Self::Codex => {
                command.args(["login", "status"]).stdout(Stdio::null());
                tokio::time::timeout(Duration::from_secs(12), command.status())
                    .await
                    .context("检测本地 CLI 登录超时")?
                    .context("无法启动本地 CLI")?
                    .success()
            }
            Self::Claude => {
                command.args(["auth", "status"]).stdout(Stdio::piped());
                tokio::time::timeout(Duration::from_secs(12), async {
                    use tokio::io::AsyncReadExt;
                    let mut child = command.spawn().context("无法启动本地 CLI")?;
                    let mut bytes = zeroize::Zeroizing::new(Vec::new());
                    let stdout = child.stdout.take().context("无法读取本地 CLI 状态")?;
                    stdout.take(16 * 1024 + 1).read_to_end(&mut bytes).await?;
                    ensure!(bytes.len() <= 16 * 1024, "本地 CLI 状态输出过大");
                    let success = child.wait().await?.success();
                    Ok::<_, anyhow::Error>(
                        success
                            && serde_json::from_slice::<serde_json::Value>(&bytes)
                                .is_ok_and(|body| body["loggedIn"] == true),
                    )
                })
                .await
                .context("检测本地 CLI 登录超时")??
            }
        };
        Ok(if ready {
            Status::Ready
        } else {
            Status::NeedsLogin
        })
    }
}
