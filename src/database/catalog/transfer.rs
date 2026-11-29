use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

pub(in crate::database) mod xlsx;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Csv,
    Tsv,
    Xlsx,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Tsv => "tsv",
            Self::Xlsx => "xlsx",
        }
    }

    pub(in crate::database) fn delimiter(self) -> u8 {
        match self {
            Self::Csv | Self::Xlsx => b',',
            Self::Tsv => b'\t',
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Transfer {
    Import { path: PathBuf, format: Format },
    Export { path: PathBuf, format: Format },
}

pub(in crate::database) fn export_file(path: &Path) -> Result<tempfile::NamedTempFile> {
    let directory = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    tempfile::NamedTempFile::new_in(directory).context("无法在保存目录创建临时文件")
}
