use super::*;
use std::{
    fs::File,
    io::{Read, Seek},
    sync::{Mutex, atomic::AtomicUsize},
};

const HISTORY_BUFFER_BYTES: usize = 16 * 1024 * 1024;

#[derive(Default)]
struct BatchBodyBudget {
    buffered: AtomicUsize,
    history_pending: AtomicBool,
    #[cfg(test)]
    history_reads_avoided: AtomicUsize,
}

#[derive(Clone, Default)]
pub(super) struct BatchBodyBuffer(Arc<BatchBodyBudget>);

impl BatchBodyBuffer {
    pub(super) fn set_history_pending(&self, pending: bool) {
        self.0.history_pending.store(pending, Ordering::Relaxed);
    }

    fn reserve(&self, bytes: Arc<[u8]>) -> Option<BufferedBody> {
        // Reusing an idle queue's next body avoids a read without growing a backlog in RAM.
        if self.0.history_pending.load(Ordering::Relaxed) {
            return None;
        }
        self.0
            .buffered
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(bytes.len())
                    .filter(|total| *total <= HISTORY_BUFFER_BYTES)
            })
            .ok()?;
        Some(BufferedBody {
            bytes,
            buffer: self.clone(),
        })
    }

    #[cfg(test)]
    pub(super) fn history_reads_avoided(&self) -> usize {
        self.0.history_reads_avoided.load(Ordering::Relaxed)
    }
}

struct BufferedBody {
    bytes: Arc<[u8]>,
    buffer: BatchBodyBuffer,
}

impl Drop for BufferedBody {
    fn drop(&mut self) {
        self.buffer
            .0
            .buffered
            .fetch_sub(self.bytes.len(), Ordering::Relaxed);
    }
}

struct StoredBody {
    file: File,
    original: Option<BufferedBody>,
}

#[derive(Clone)]
pub(super) struct BatchBody {
    stored: Arc<Mutex<StoredBody>>,
    len: usize,
}

impl BatchBody {
    pub(super) fn spool(
        response: &mut api::Response,
        buffer: &BatchBodyBuffer,
    ) -> Result<Option<Self>> {
        if response.body.is_empty() {
            return Ok(None);
        }
        let mut file = tempfile::tempfile().context("创建批量响应临时文件失败")?;
        file.write_all(&response.body)
            .context("写入批量响应临时文件失败")?;
        let len = response.body.len();
        let original = buffer.reserve(std::mem::take(&mut response.body));
        Ok(Some(Self {
            stored: Arc::new(Mutex::new(StoredBody { file, original })),
            len,
        }))
    }

    pub(super) fn read(&self) -> Result<Arc<[u8]>> {
        self.read_body(false)
    }

    pub(super) fn read_for_history(&self) -> Result<Arc<[u8]>> {
        self.read_body(true)
    }

    fn read_body(&self, for_history: bool) -> Result<Arc<[u8]>> {
        let mut stored = self.stored.lock().expect("批量响应临时文件锁已中毒");
        if let Some(original) = &stored.original {
            let bytes = original.bytes.clone();
            if for_history {
                #[cfg(test)]
                original
                    .buffer
                    .0
                    .history_reads_avoided
                    .fetch_add(1, Ordering::Relaxed);
                stored.original = None;
            }
            return Ok(bytes);
        }
        stored.file.rewind().context("定位批量响应正文失败")?;
        let mut body: Arc<[u8]> = std::iter::repeat_n(0, self.len).collect();
        stored
            .file
            .read_exact(Arc::get_mut(&mut body).unwrap())
            .context("读取批量响应正文失败")?;
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{BatchBody, BatchBodyBuffer, HISTORY_BUFFER_BYTES};
    use devkit::api;
    use std::sync::Arc;

    #[test]
    fn history_handoff_reuses_bytes_and_falls_back_when_the_buffer_is_full() {
        let buffer = BatchBodyBuffer::default();
        let mut response = api::Response {
            body: vec![42; HISTORY_BUFFER_BYTES].into(),
            ..Default::default()
        };
        let large = response.body.clone();
        let first = BatchBody::spool(&mut response, &buffer).unwrap().unwrap();

        let small: Arc<[u8]> = [0, 255, 42].as_slice().into();
        response.body = small.clone();
        let second = BatchBody::spool(&mut response, &buffer).unwrap().unwrap();
        let read = second.read_for_history().unwrap();
        assert_eq!(read, small);
        assert!(!Arc::ptr_eq(&read, &small));

        assert!(Arc::ptr_eq(&first.read_for_history().unwrap(), &large));
        response.body = small.clone();
        let third = BatchBody::spool(&mut response, &buffer).unwrap().unwrap();
        assert!(Arc::ptr_eq(&third.read_for_history().unwrap(), &small));
        assert_eq!(buffer.history_reads_avoided(), 2);
        assert_eq!(third.read().unwrap(), small);

        buffer.set_history_pending(true);
        response.body = small.clone();
        let queued = BatchBody::spool(&mut response, &buffer).unwrap().unwrap();
        assert!(!Arc::ptr_eq(&queued.read_for_history().unwrap(), &small));
        assert_eq!(buffer.history_reads_avoided(), 2);
    }
}

#[derive(Clone)]
pub(super) struct BatchResponse {
    pub(super) metadata: api::Response,
    pub(super) body: BatchBody,
}

impl BatchResponse {
    pub(super) fn load(&self) -> Result<api::Response> {
        Ok(api::Response {
            body: self.body.read()?,
            ..self.metadata.clone()
        })
    }
}

impl RequestOutputs {
    pub(super) fn clear_inactive_batch_response(&mut self, active: Option<&str>) {
        if self
            .loaded_batch_response
            .as_deref()
            .is_some_and(|id| Some(id) != active || !self.batch_responses.contains_key(id))
        {
            self.responses
                .remove(self.loaded_batch_response.take().unwrap().as_str());
        }
        if self.batch_response_load.as_ref().is_some_and(|(id, _)| {
            Some(id.as_str()) != active || !self.batch_responses.contains_key(id)
        }) {
            self.batch_response_load = None;
        }
    }
}

impl ApiActions<'_> {
    pub(super) fn load_active_batch_response(
        &mut self,
        window: &Window,
        cx: &mut Context<Workbench>,
    ) {
        self.api
            .outputs
            .clear_inactive_batch_response(self.api.saved.active_request.as_deref());
        let Some(id) = self.api.saved.active_request.clone() else {
            return;
        };
        if self.api.outputs.responses.contains_key(&id)
            || self.api.outputs.batch_response_load.is_some()
        {
            return;
        }
        let Some(cached) = self.api.outputs.batch_responses.get(&id).cloned() else {
            return;
        };
        let request_id = id.clone();
        let task = cx.spawn_in(window, async move |view, cx| {
            let result = cx.background_spawn(async move { cached.load() }).await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.api.outputs.batch_response_load = None;
                if this.api.saved.active_request.as_ref() != Some(&request_id) {
                    return;
                }
                match result {
                    Ok(response) => {
                        this.api
                            .outputs
                            .responses
                            .insert(request_id.clone(), response);
                        if this.api.outputs.deferred_assertions.remove(&request_id) {
                            this.api_actions().revalidate(cx);
                        }
                        this.api.outputs.loaded_batch_response = Some(request_id);
                        this.api_actions().refresh_output(window, cx);
                    }
                    Err(error) => this.api.result(Err(error)),
                }
                cx.notify();
            });
        });
        self.api.outputs.batch_response_load = Some((id, task));
    }
}
