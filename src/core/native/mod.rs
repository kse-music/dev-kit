pub(crate) mod config;
mod diff;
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
        Tool::Diff => diff::execute(r, &cancel),
        _ => bail!("不支持的本地工具：{}", r.tool.id()),
    };
    ensure!(!cancel.load(Ordering::Relaxed), "任务已取消");
    out
}
