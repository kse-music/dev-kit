use crate::{catalog::Tool, native, workspace::Draft};
use anyhow::{Context, Result, ensure};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Request {
    pub tool: Tool,
    pub action: String,
    pub input: String,
    pub secondary: String,
    pub options: BTreeMap<String, String>,
}
impl Request {
    pub fn from_draft(d: &Draft, action: &str) -> Self {
        Self {
            tool: d.tool,
            action: action.into(),
            input: d.input.clone(),
            secondary: d.secondary.clone(),
            options: d.options.clone(),
        }
    }
    pub fn option(&self, key: &str) -> &str {
        self.options.get(key).map(String::as_str).unwrap_or("")
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Output {
    pub text: String,
    pub message: String,
    pub details: Value,
    pub options: BTreeMap<String, String>,
    #[serde(rename = "replaceInput")]
    pub replace_input: bool,
    pub image: Option<std::path::PathBuf>,
}
impl Output {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Default::default()
        }
    }
    pub fn json(value: Value) -> Result<Self> {
        Ok(Self::text(serde_json::to_string_pretty(&value)?))
    }
}
pub struct Engine;
impl Engine {
    pub fn new() -> Self {
        Self
    }
    pub fn execute(&mut self, r: &Request, cancel: Arc<AtomicBool>) -> Result<Output> {
        ensure!(!cancel.load(Ordering::Relaxed), "任务已取消");
        match r.tool {
            Tool::Base64 => base64_text(r),
            Tool::Jwt => jwt(r),
            Tool::Attendance => attendance(r),
            Tool::Markdown => Ok(Output::text(crate::documents::markdown_html(&r.input))),
            _ => native::execute(r, cancel),
        }
    }
}
pub fn decode_base64(value: &str) -> Result<Vec<u8>> {
    let compact: String = value
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '\u{feff}')
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            _ => c,
        })
        .collect();
    ensure!(!compact.is_empty(), "请先输入需要解码的 Base64 内容");
    let (payload, padding) = compact
        .find('=')
        .map(|index| (&compact[..index], &compact[index..]))
        .unwrap_or((&compact, ""));
    ensure!(
        padding.is_empty()
            || (padding.len() <= 2 && padding.chars().all(|c| c == '=') && compact.len() % 4 == 0),
        "Base64 填充格式或长度无效"
    );
    ensure!(payload.len() % 4 != 1, "Base64 内容长度无效");
    let mut text = payload.to_string();
    while text.len() % 4 != 0 {
        text.push('=')
    }
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true),
    );
    engine.decode(text).context("Base64 格式无效")
}
fn base64_text(r: &Request) -> Result<Output> {
    if r.input.is_empty() {
        return Ok(Output::default());
    }
    if r.option("mode") == "decode" {
        return Ok(Output::text(
            String::from_utf8(decode_base64(&r.input)?)
                .context("Base64 内容不是有效的 UTF-8 文本")?,
        ));
    }
    Ok(Output::text(if r.option("variant") == "url" {
        URL_SAFE_NO_PAD.encode(r.input.as_bytes())
    } else {
        STANDARD.encode(r.input.as_bytes())
    }))
}
fn jwt(r: &Request) -> Result<Output> {
    let token = r.input.trim();
    let token = if token
        .get(..6)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("bearer"))
        && token
            .get(6..)
            .and_then(|s| s.chars().next())
            .is_some_and(char::is_whitespace)
    {
        token[6..].trim()
    } else {
        token
    };
    let parts: Vec<_> = token.split('.').collect();
    ensure!(
        parts.len() == 3,
        "JWT 必须由 Header、Payload、Signature 三部分组成"
    );
    let header: Value =
        serde_json::from_slice(&decode_base64(parts[0])?).context("JWT Header 不是有效 JSON")?;
    let payload: Value =
        serde_json::from_slice(&decode_base64(parts[1])?).context("JWT Payload 不是有效 JSON")?;
    ensure!(
        header.is_object() && payload.is_object(),
        "JWT Header 与 Payload 必须是 JSON 对象"
    );
    let now = Utc::now().timestamp() as f64;
    let claims:Vec<_>=["iat","nbf","exp"].into_iter().filter_map(|key|payload[key].as_f64().map(|value|json!({"claim":key,"value":value,"datetime":DateTime::from_timestamp_millis((value*1000.0)as i64).map(|d|d.with_timezone(&Local).to_rfc3339()),"status":match key{"exp"=>if value<=now{"已过期"}else{"尚未过期"},"nbf"=>if value>now{"尚未生效"}else{"已经生效"},_=>"签发时间"}}))).collect();
    let signature_bytes = if parts[2].is_empty() {
        0
    } else {
        decode_base64(parts[2])?.len()
    };
    Output::json(
        json!({"token":token,"header":header,"payload":payload,"signature":parts[2],"signatureBytes":signature_bytes,"claims":claims,"notice":"仅解析令牌结构，未验证签名真实性"}),
    )
}
pub fn attendance_url(r: &Request) -> Result<url::Url> {
    ensure!(!r.option("date").is_empty(), "请选择日期");
    chrono::NaiveDate::parse_from_str(r.option("date"), "%Y-%m-%d").context("日期无效")?;
    let repair = matches!(r.action.as_str(), "repairIn" | "repairOut");
    let mut url = url::Url::parse(&format!(
        "{}{}",
        r.option("baseUrl").trim().trim_end_matches('/'),
        if repair { "/bk" } else { "/dk" }
    ))
    .context("考勤接口地址无效")?;
    ensure!(
        matches!(url.scheme(), "https" | "http"),
        "考勤接口必须使用 HTTP 或 HTTPS"
    );
    url.query_pairs_mut().append_pair("date", r.option("date"));
    if !repair {
        url.query_pairs_mut()
            .append_pair("deviceName", r.option("deviceName"));
    }
    if r.action == "clockOut" {
        url.query_pairs_mut().append_pair("hour", "19");
    }
    if r.action == "repairIn" {
        url.query_pairs_mut().append_pair("xb", "false");
    }
    Ok(url)
}
fn attendance(r: &Request) -> Result<Output> {
    let url = attendance_url(r)?;
    let response = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()?
        .get(url)
        .header("Accept", "application/json, text/plain;q=0.9")
        .send()
        .context("考勤请求连接失败")?;
    let status = response.status();
    let text = response.text()?;
    ensure!(status.is_success(), "考勤接口返回 HTTP {}", status.as_u16());
    Ok(Output::text(
        serde_json::from_str::<Value>(&text)
            .map(|v| serde_json::to_string_pretty(&v).unwrap())
            .unwrap_or(text),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn base64_padding_and_jwt_signature_contract() {
        assert_eq!(decode_base64("YQ").unwrap(), b"a");
        assert_eq!(decode_base64("YQ==").unwrap(), b"a");
        for input in ["YQ=", "A", "====", "YQ==x", "   "] {
            assert!(decode_base64(input).is_err(), "{input}");
        }
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"none","typ":"JWT"}"#);
        let payload = URL_SAFE_NO_PAD.encode(br#"{"exp":0}"#);
        let mut r = req(Tool::Jwt, &format!("Bearer\t{header}.{payload}."));
        let value: Value = serde_json::from_str(&jwt(&r).unwrap().text).unwrap();
        assert_eq!(value["signatureBytes"], 0);
        assert_eq!(value["claims"][0]["status"], "已过期");
        r.input = format!("{header}.{payload}.!");
        assert!(jwt(&r).is_err());
        r.input = "中文不是JWT".into();
        assert!(jwt(&r).is_err());
    }
    fn req(tool: Tool, input: &str) -> Request {
        let mut d = Draft::new(tool);
        d.input = input.into();
        Request::from_draft(&d, "run")
    }
    #[test]
    fn utf8_base64_roundtrip() {
        let mut r = req(Tool::Base64, "你好🌍");
        let encoded = base64_text(&r).unwrap().text;
        r.input = encoded;
        r.options.insert("mode".into(), "decode".into());
        assert_eq!(base64_text(&r).unwrap().text, "你好🌍");
    }
    #[test]
    fn attendance_requests_are_only_built_not_sent() {
        let mut r = req(Tool::Attendance, "");
        r.options.insert("date".into(), "2026-11-12".into());
        r.options
            .insert("baseUrl".into(), "https://example.test/api/".into());
        r.action = "repairIn".into();
        let url = attendance_url(&r).unwrap();
        assert_eq!(url.path(), "/api/bk");
        assert!(url.query().unwrap().contains("xb=false"));
    }
}
