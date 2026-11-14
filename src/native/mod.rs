pub(crate) mod config;
mod crypto;
mod diff;
mod formatting;
pub(crate) mod json;
use crate::{
    catalog::Tool,
    engine::{Output, Request},
};
use anyhow::{Result, bail, ensure};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
pub fn execute(r: &Request, cancel: Arc<AtomicBool>) -> Result<Output> {
    ensure!(!cancel.load(Ordering::Relaxed), "任务已取消");
    let out = match r.tool {
        Tool::Json => json::execute(r),
        Tool::Config => config::execute(r),
        Tool::Html => formatting::html(r),
        Tool::Diff => diff::execute(r),
        Tool::Sm2 => crypto::sm2(r),
        Tool::Sm3 => crypto::sm3(r),
        Tool::Sm4 => crypto::sm4(r, &cancel),
        _ => bail!("不支持的本地工具：{}", r.tool.id()),
    };
    ensure!(!cancel.load(Ordering::Relaxed), "任务已取消");
    out
}
