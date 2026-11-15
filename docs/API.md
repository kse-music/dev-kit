# API 使用说明

API 工作区以 Talend API Tester 免费插件的本地请求、调试与测试能力为参考，使用 DevKit 的中文原生界面。互操作参考包括免费插件 25.20.0 和 Talend v6 仓库格式。实现与自动化验证不依赖浏览器或 JavaScript 运行时；Windows 实操范围见 [API 桌面验收记录](ACCEPTANCE.md#2026-11-15-api-windows-原生桌面验收)。

## 请求与响应

1. 在 API 侧栏新建请求，选择方法并填写 URL。直接编辑 URL 的查询串会同步参数表；编辑参数表也会同步 URL。参数支持重复键、启停和名称/值已编码标记。
2. 在 Headers 使用表格或 Raw 编辑，提供名称和值建议。Host、Content-Length 由客户端生成。Raw 中未完成或格式错误的内容只保留当前会话，修正后按解析后的请求头自动保存。
3. Body 支持文本、JSON、XML、HTML、URL 编码表单、multipart 和二进制文件。选择正文类型会提供默认 Content-Type，显式请求头可以覆盖。文件字段可设置发送文件名和媒体类型；重启后需重新选择文件。
4. Auth 支持 Basic、Bearer 和 API Key；API Key 可放在 Header 或 Query。显式 Authorization 请求头优先。也可以直接使用请求头与环境表达式生成认证值。
5. 点击发送或在请求编辑页按 `Ctrl Enter`。说明/设置中可覆盖全局超时、重定向策略和 Cookie 行为。默认超时 30 秒、不跟随重定向；始终验证 TLS 证书，不自动重试。回环地址绕过系统代理。

响应展示状态、耗时、大小和响应头，支持 Raw、Hex、Pretty、Preview。JSON/XML 提供高亮、行号、折叠与编辑器搜索。链接页汇总 JSON、XML、HTML 及响应头中的链接，点击后生成 GET 请求，需要再次点击发送；HTML 表单也先转换为可编辑请求。发送头页可以将客户端生成的可编辑请求头加入当前请求定义。

复制正文会格式化 JSON/XML；下载保留响应正文的字节，不经过文本转换。gzip、brotli、deflate 内容编码先解压，响应头仍保留服务器返回的编码和长度。转请求体会在需要时改为 POST，二进制正文通过当前会话的临时文件关联。图片及 HTML 使用原生安全预览，不执行脚本，不保证复杂 CSS 与 Chrome 一致。

## 组织、历史与场景

- 项目、服务和场景只属于 API 工作区。支持新建、说明、重命名、复制、移动和删除；资源可拖入目录或拖回根目录，移动会检查循环关系。多请求标签分别保存草稿。
- 目录表单提供批量执行。项目和服务按名称顺序执行；场景通过上下箭头调整顺序，失败停止。批量运行中的子场景失败后跳过其余子请求，其他目录仍可继续运行。
- 执行结果随每个请求完成更新，提供每步响应、断言和失败原因。新一轮场景不会使用本轮待执行请求上次留下的响应；上游未执行时引用会报错。
- 历史按时间和 URL 展示，可搜索、恢复为新请求、再次编辑发送或删除。完整请求和响应在当前会话可用，重启后只恢复脱敏请求及执行摘要。
- 取消或编辑正在执行的请求会终止活动网络任务并使旧回调失效。取消不能撤回服务器已经处理的操作。程序不会自动重放请求。

## 环境、表达式与断言

创建环境，填写变量并在顶部启用。私密变量仅保留当前会话。URL、请求头、查询参数、表单、文本正文和断言预期值支持 `${…}`，例如：

```text
${"baseUrl"}/items
Basic ${"credentials".base64()}
${"Project"."Create"."response"."body"."id"}
${timestamp().addTime("DAY", "-1")}
```

字段旁的 `ƒ` 打开表达式构建器，选择环境变量、请求数据或函数模板，查看当前求值结果，插入原字段光标处。支持时间戳、UUID、随机数/字符串、Base64、大小写、长度、截取、JSONPath/XPath、SHA/MD5/HMAC、引号、数学运算及日期转换。仓库内请求可使用完整路径引用；短名称仅在唯一时可用。移动、重命名和复制资源时更新对应请求路径引用。

断言可以检查状态码/文本、响应头、正文/长度、耗时、JSONPath 和 XPath。支持相等、不等、大小比较、存在、长度、包含和 JavaScript 风格正则。缺失目标、无效选择器、格式错误或不适用运算会显示失败原因。修改断言会重新检查已有响应；实际值可以复制或填入预期。JSON 数值断言保留大数区别，数学表达式沿用浮点运算语义。

## 导入与导出

从文件、粘贴 JSON/YAML 或 HTTP 地址导入，先预览资源数量和警告，再确认写入。导入不会自动发送请求。同名项目默认保留双方，也可显式选择覆盖；目录层级、场景顺序及环境变量分别映射到原生模型。

| 格式 | 支持范围 |
| --- | --- |
| Talend v6 JSON | 项目、服务、场景、请求、表单、环境及标准断言；DevKit 扩展保留原生配置 |
| Postman v2.0/v2.1 | 文件夹、请求、变量、Basic/Bearer/API Key、正文和表单；转换可识别的状态码和正文包含断言，其他脚本报告警告且不执行 |
| Swagger 2.0 / OpenAPI 3.x | JSON/YAML、路径、参数、正文示例、认证及文档内 `$ref`；使用首个服务器和正文媒体类型，外部 `$ref` 明确报错，需要先合并文档 |
| HAR 1.2 | 按原顺序创建场景，导入请求、请求头、查询及表单/文本正文；服务器管理的 Host 和 Content-Length 不复制 |

导出全部或多选资源、环境为 Talend v6 仓库 JSON；请求含标准 Talend 断言，并通过扩展保留 DevKit 特有配置。导出同样移除敏感值，不包含历史响应和上传路径。合成示例见 `tests/fixtures/api/`。

Talend v6 使用统一的参数 `encoded` 标记；DevKit 的名称和值独立编码状态通过扩展保留。导出到标准 v6 时，混合标记参数会转换为普通参数值。

## 保存与隐私边界

普通定义、目录、环境、打开的标签、设置及历史摘要保存在 v3 工作空间，兼容迁移 v1/v2。认证密码/Token、Cookie、私密变量、用户标记的字段或正文、上传路径和完整响应不自动落盘；整请求私密标记只保留资源入口。普通键值字段和合法 JSON 中的常见密码、Token、Authorization 等敏感键自动识别；不完整或无效的 JSON 正文只保留当前会话。其他自定义正文和非标准字段中的敏感内容需要手动标记私密。

常见的环境变量引用可以保留在敏感字段定义中，变量的实际私密值仍移除。Raw Header 草稿只在当前会话保留，验证后的普通请求头可恢复。Cookie 使用 DevKit 的独立会话，可以手动添加和清空，不读取 Chrome 的登录态。

不会接入 Talend 账号、云同步、团队协作或 Maven/CI 服务。用户主动复制 cURL、复制正文或下载响应时，会输出当前选择的会话内容。

参考：[免费插件](https://chromewebstore.google.com/detail/talend-api-tester-free-ed/aejoelaoggembcahagimdiliamlcdmfm)、[表达式函数](https://help.qlik.com/talend/en-US/api-tester-user-guide/Cloud/transforming-data)、[断言运算](https://help.qlik.com/talend/en-US/api-tester-user-guide/Cloud/assertion-operators)、[场景](https://help.qlik.com/talend/en-US/api-tester-user-guide/Cloud/scenarios)。
