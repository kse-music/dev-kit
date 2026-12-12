use super::{Field, Request, RequestOutput, SavedApi, assertions, query_string};
use anyhow::{Context, Result, ensure};
use std::sync::Arc;

pub fn request_address(request: &Request) -> String {
    let query = query_string(&request.query);
    if query.is_empty() {
        request.url.clone()
    } else {
        format!("{}?{}", request.url, query)
    }
}

fn parse_raw_headers(source: &str) -> Result<Vec<Field>> {
    source
        .lines()
        .filter(|s| !s.trim().is_empty())
        .map(|line| {
            let (name, value) = line.split_once(':').context("请求头每行需为 Name: Value")?;
            ensure!(!name.trim().is_empty(), "请求头名称不能为空");
            Ok(Field::new(name.trim(), value.trim()))
        })
        .collect()
}
pub fn updated_raw_headers(source: &str, previous: &[Field]) -> Result<Vec<Field>> {
    let mut headers = parse_raw_headers(source)?;
    if source == raw_header_text(previous) {
        return Ok(previous.to_vec());
    }
    for field in &mut headers {
        if let Some(old) = previous
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(&field.name))
        {
            field.secret = old.sensitive();
        }
    }
    Ok(headers)
}
pub fn raw_header_text(headers: &[Field]) -> String {
    headers
        .iter()
        .filter(|f| f.enabled)
        .map(|f| format!("{}: {}", f.name, f.value))
        .collect::<Vec<_>>()
        .join("\n")
}

impl Request {
    /// Preserve disabled rows and field metadata when editing just the URL.
    pub fn update_address(&mut self, address: &str, previous: Vec<Field>) -> bool {
        self.query.clear();
        self.set_url(address);
        if query_string(&previous) == query_string(&self.query) {
            self.query = previous;
            return false;
        }
        for field in &mut self.query {
            field.secret = previous
                .iter()
                .any(|old| old.secret && old.name == field.name);
        }
        true
    }

    pub fn validate_for_save(&self) -> Result<()> {
        ensure!(!self.name.trim().is_empty(), "请求名称不能为空");
        if let Some(source) = &self.raw_headers {
            parse_raw_headers(source)?;
        }
        Ok(())
    }

    pub fn changed_from(&self, saved: &Request) -> bool {
        if self == saved {
            return false;
        }
        let comparable = |mut request: Request| {
            for field in request
                .query
                .iter_mut()
                .chain(&mut request.headers)
                .chain(&mut request.body.fields)
            {
                field.secret = field.sensitive();
            }
            request
        };
        comparable(self.clone()) != comparable(saved.clone())
    }
}

impl SavedApi {
    pub fn open_new_request(&mut self, request: Request) {
        self.open_tabs.push(request.id.clone());
        self.active_request = Some(request.id.clone());
        self.requests.push(request);
    }

    pub fn set_request_output(
        &mut self,
        id: &str,
        mut output: RequestOutput,
        recheck: bool,
    ) -> Result<()> {
        let request = self
            .requests
            .iter()
            .find(|request| request.id == id)
            .context("请求不存在")?;
        if recheck && let Some(response) = &output.response {
            output.verdicts = assertions::evaluate_all(
                &request.assertions,
                response,
                self.environment_variables(),
            );
        }
        self.deferred_outputs.remove(id);
        if output == RequestOutput::default() {
            self.request_outputs.remove(id);
        } else {
            self.request_outputs.insert(id.to_owned(), Arc::new(output));
        }
        Ok(())
    }

    /// Only apply the captured request and its output. Tree moves and other
    /// requests may have changed while the snapshot was being written.
    pub fn apply_request_save(&mut self, mut snapshot: Self, id: &str) -> Result<()> {
        let index = snapshot
            .requests
            .iter()
            .position(|request| request.id == id)
            .context("请求不存在")?;
        let mut request = snapshot.requests.swap_remove(index);
        if let Some(current) = self.requests.iter_mut().find(|request| request.id == id) {
            request.parent = current.parent.take();
            *current = request;
        } else {
            self.requests.push(request);
        }
        self.deferred_outputs.remove(id);
        match snapshot.request_outputs.remove(id) {
            Some(output) => {
                self.request_outputs.insert(id.to_owned(), output);
            }
            None => {
                self.request_outputs.remove(id);
            }
        }
        Ok(())
    }
}
