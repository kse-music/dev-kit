use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tool {
    Json,
    Config,
    Html,
    Diff,
    Markdown,
    Mermaid,
    Base64,
    Sm2,
    Sm3,
    Sm4,
    Jwt,
    Attendance,
}

pub const TOOLS: &[Tool] = &[
    Tool::Json,
    Tool::Config,
    Tool::Html,
    Tool::Diff,
    Tool::Markdown,
    Tool::Mermaid,
    Tool::Base64,
    Tool::Sm2,
    Tool::Sm3,
    Tool::Sm4,
    Tool::Jwt,
    Tool::Attendance,
];

#[derive(Clone, Debug)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub default: &'static str,
    pub choices: &'static [(&'static str, &'static str)],
    pub secret: bool,
}

impl Field {
    pub const fn text(key: &'static str, label: &'static str, default: &'static str) -> Self {
        Self {
            key,
            label,
            default,
            choices: &[],
            secret: false,
        }
    }
    pub const fn choice(
        key: &'static str,
        label: &'static str,
        default: &'static str,
        choices: &'static [(&'static str, &'static str)],
    ) -> Self {
        Self {
            key,
            label,
            default,
            choices,
            secret: false,
        }
    }
    pub fn secret(mut self) -> Self {
        self.secret = true;
        self
    }
}

const INDENT: &[(&str, &str)] = &[("2", "2 空格"), ("4", "4 空格"), ("tab", "Tab")];
const BOOL: &[(&str, &str)] = &[("false", "关闭"), ("true", "开启")];
const FORMATS: &[(&str, &str)] = &[
    ("yaml", "YAML"),
    ("toml", "TOML"),
    ("properties", "Properties"),
    ("json", "JSON"),
    ("xml", "XML"),
];

impl Tool {
    pub fn matches(self, query: &str) -> bool {
        let aliases = match self {
            Self::Json => "schema validate 校验",
            Self::Config => "yaml toml properties xml cfg",
            Self::Html => "htm format beautify 网页",
            Self::Diff => "diff compare",
            Self::Markdown => "md pdf editor",
            Self::Mermaid => "diagram flowchart sequence 流程图 时序图",
            Self::Base64 => "base64url utf8",
            Self::Jwt => "jwt token 令牌",
            _ => "",
        };
        format!("{} {} {} {}", self.name(), self.id(), self.group(), aliases)
            .to_lowercase()
            .contains(&query.to_lowercase())
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Config => "config-converter",
            Self::Html => "html",
            Self::Diff => "text-diff",
            Self::Markdown => "markdown",
            Self::Mermaid => "mermaid",
            Self::Base64 => "base64",
            Self::Sm2 => "sm2",
            Self::Sm3 => "sm3",
            Self::Sm4 => "sm4",
            Self::Jwt => "jwt",
            Self::Attendance => "attendance",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Json => "JSON 工作台",
            Self::Config => "配置格式转换",
            Self::Html => "HTML 格式化",
            Self::Diff => "文本比较",
            Self::Markdown => "Markdown 编辑器",
            Self::Mermaid => "Mermaid 编辑器",
            Self::Base64 => "Base64 编解码",
            Self::Sm2 => "SM2 加解密",
            Self::Sm3 => "SM3 摘要签名",
            Self::Sm4 => "SM4 加解密",
            Self::Jwt => "JWT 解析",
            Self::Attendance => "考勤操作",
        }
    }
    pub fn group(self) -> &'static str {
        match self {
            Self::Base64 | Self::Sm2 | Self::Sm3 | Self::Sm4 | Self::Jwt => "密码与编码",
            Self::Attendance => "专用工具",
            _ => "数据处理",
        }
    }
    pub fn sensitive(self) -> bool {
        matches!(self, Self::Sm2 | Self::Sm3 | Self::Sm4 | Self::Jwt)
    }
    pub fn language(self) -> &'static str {
        match self {
            Self::Json | Self::Jwt => "json",
            Self::Html => "html",
            Self::Config => "yaml",
            Self::Markdown => "markdown",
            _ => "plain_text",
        }
    }
    pub fn input_label(self) -> &'static str {
        match self {
            Self::Diff => "原始文本",
            Self::Markdown | Self::Mermaid => "源码",
            Self::Sm3 => "文本 / Query 参数（JSON）",
            Self::Sm2 | Self::Sm4 => "原始文本",
            _ => "输入",
        }
    }
    pub fn secondary_label(self) -> &'static str {
        match self {
            Self::Json => "输出 / 可编辑 Schema",
            Self::Diff => "修改后文本",
            Self::Sm2 | Self::Sm4 => "十六进制密文",
            Self::Sm3 => "Form 参数（JSON）",
            _ => "输出",
        }
    }
    pub fn secondary_editable(self) -> bool {
        matches!(
            self,
            Self::Json | Self::Diff | Self::Sm2 | Self::Sm3 | Self::Sm4
        )
    }
    pub fn actions(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Json => &[
                ("format", "格式化"),
                ("minify", "压缩"),
                ("schema", "推断 Schema"),
                ("validate", "校验 Schema"),
            ],
            Self::Config => &[("convert", "转换"), ("swap", "交换"), ("sample", "示例")],
            Self::Html => &[("format", "格式化"), ("sample", "示例")],
            Self::Base64 => &[("run", "转换"), ("swap", "交换")],
            Self::Diff => &[("compare", "比较"), ("swap", "交换")],
            Self::Markdown => &[("preview", "预览"), ("pdf", "导出 PDF"), ("sample", "示例")],
            Self::Mermaid => &[
                ("preview", "渲染"),
                ("format-source", "整理源码"),
                ("reset-template", "重置模板"),
                ("svg", "SVG"),
                ("png", "PNG"),
                ("jpeg", "JPG"),
                ("pdf", "PDF"),
                ("fullscreen", "全屏"),
            ],
            Self::Sm2 => &[
                ("encrypt", "加密"),
                ("decrypt", "解密"),
                ("keypair", "生成密钥对"),
            ],
            Self::Sm3 => &[("digest", "消息摘要"), ("sign", "接口签名")],
            Self::Sm4 => &[("encrypt", "加密"), ("decrypt", "解密")],
            Self::Jwt => &[("run", "解析")],
            Self::Attendance => &[
                ("clockIn", "上班打卡"),
                ("clockOut", "下班打卡"),
                ("repairIn", "上班补卡"),
                ("repairOut", "下班补卡"),
            ],
        }
    }
    pub fn fields(self) -> Vec<Field> {
        use Field as F;
        match self {
            Self::Json => vec![
                F::choice(
                    "mode",
                    "工作模式",
                    "format",
                    &[("format", "格式处理"), ("schema", "JSON Schema")],
                ),
                F::choice("indent", "缩进", "2", INDENT),
            ],
            Self::Config => vec![
                F::choice("from", "源格式", "yaml", FORMATS),
                F::choice("to", "目标格式", "json", FORMATS),
                F::choice("indent", "缩进", "2", &INDENT[..2]),
            ],
            Self::Html => vec![
                F::choice("indent", "缩进", "2", INDENT),
                F::text("printWidth", "换行宽度", "100"),
            ],
            Self::Diff => vec![
                F::choice("ignoreWhitespace", "忽略空白", "false", BOOL),
                F::choice("ignoreCase", "忽略大小写", "false", BOOL),
                F::choice("ignoreBlankLines", "忽略空行", "false", BOOL),
                F::choice(
                    "view",
                    "视图",
                    "split",
                    &[("split", "左右分栏"), ("unified", "统一视图")],
                ),
            ],
            Self::Base64 => vec![
                F::choice(
                    "mode",
                    "方向",
                    "encode",
                    &[("encode", "编码"), ("decode", "解码")],
                ),
                F::choice(
                    "variant",
                    "编码格式",
                    "standard",
                    &[("standard", "Base64"), ("url", "Base64URL")],
                ),
            ],
            Self::Sm2 => vec![
                F::choice("mode", "密文排列", "1", &[("1", "C1C3C2"), ("0", "C1C2C3")]),
                F::text("publicKey", "公钥（04 开头）", ""),
                F::text("privateKey", "私钥", "").secret(),
            ],
            Self::Sm3 => vec![F::text("jsonBody", "JSON Body（签名模式）", "")],
            Self::Sm4 => vec![
                F::choice("mode", "模式", "cbc", &[("cbc", "CBC"), ("ecb", "ECB")]),
                F::text("key", "Key（32 位 Hex）", "").secret(),
                F::text("iv", "IV（32 位 Hex）", ""),
            ],
            Self::Attendance => vec![
                F::text("date", "日期 YYYY-MM-DD", ""),
                F::text("baseUrl", "接口地址", "http://devops.hiboot.cn/api"),
                F::choice(
                    "deviceName",
                    "地点",
                    "上海海乂知信息科技有限公司_90941",
                    &[
                        ("上海海乂知信息科技有限公司_90941", "同和国际大厦"),
                        ("紫金研创中心4楼", "紫金研创中心 4 楼"),
                    ],
                ),
            ],
            Self::Mermaid => vec![F::choice(
                "template",
                "图表模板",
                "flowchart",
                &[
                    ("flowchart", "流程图"),
                    ("sequence", "时序图"),
                    ("class", "类图"),
                    ("state", "状态图"),
                    ("er", "ER 图"),
                    ("journey", "用户旅程图"),
                    ("gantt", "甘特图"),
                    ("timeline", "时间线"),
                    ("pie", "饼图"),
                    ("mindmap", "思维导图"),
                    ("git", "Git 图"),
                    ("quadrant", "象限图"),
                ],
            )],
            Self::Markdown | Self::Jwt => vec![],
        }
    }
}
