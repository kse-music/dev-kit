# 架构说明

DevKit 使用 Rust 和 GPUI Kit 构建原生桌面工作台。工具计算、格式化、Schema、国密、Mermaid 及文档导出均由 Rust 实现；构建和运行不依赖 Node.js、浏览器或 JavaScript 运行时。HTML 中的脚本只作为格式化输入，不会执行。

## 模块职责

- `src/ui.rs`：GPUI Kit 原生工作台、独立模块工作区、工具标签、输入控件及任务回调。
- `src/ui/home.rs`：简洁启动首页、工具搜索及工作区/快捷工具入口；每次启动展示首页，保留草稿但只在用户进入工具区后恢复计算结果。
- `src/catalog.rs`：工具目录、选项与动作契约。
- `src/workspace.rs`：工具草稿持久化、旧版数据兼容和敏感内容隔离。
- `src/api.rs`：API 请求、资源树、环境、历史与 v3 持久化快照；敏感值隔离，以及项目层级迁移、资源移动、复制和表达式引用更新。
- `src/api/transport.rs`：独立后台线程中的 Tokio/reqwest 请求、取消、TLS 验证、重定向、Cookie 和带进度的项目/服务批量执行。
- `src/api/expressions.rs` / `assertions.rs`：原生表达式、JSONPath/XPath、哈希/日期函数及类型化断言；数值断言避免大数经浮点转换后误判。
- `src/api/exchange.rs` / `preview.rs`：Talend v6、Postman、OpenAPI/Swagger、HAR 互操作，以及安全 HTML/图片、表单和链接处理。
- `src/ui/api.rs` / `api_views.rs`：API 独立原生状态与界面，模拟文件对话框的交互回归在 `api_tests.rs`。
- `src/database.rs`：五种驱动的类型化连接配置、独立后台会话、取消命令和结果数据；MySQL 使用 mysql，PostgreSQL 使用 tokio-postgres。
- `src/database/nosql.rs` / `nosql/`：MongoDB 官方驱动、redis-rs 和 Elasticsearch HTTP 驱动；JSON/键值浏览与增删改、超时取消及写入不重试。MongoDB 使用驱动公共根证书，其余驱动使用系统信任库验证 TLS。
- `src/ui/database.rs`：数据库连接管理、SQL 编辑器、虚拟滚动结果表格与连接表单。
- `src/database/catalog.rs`：通用目录/分页契约、SQL 字段和索引查询，以及独立浏览会话；NoSQL 各自实现集合、键和索引浏览。
- `src/ui/database_browser.rs`：库表树、双击表标签、数据和结构视图、连接分组与拖拽。
- `src/database/catalog_edit.rs`：字段编辑能力、主键定位、原行冲突检查、参数化批量写入和事务结果。
- `src/ui/database_editing.rs`：表标签暂存、单元格编辑、新增/删除/恢复、提交/撤销及退出保护。
- `src/engine.rs`：Rust 实现的编码、JWT 解析和工具执行分发。
- `src/native/`：Rust 实现的 JSON/Schema、配置、格式化、差异和 SM2/3/4。JSON 保留 IEEE-754 数值、数字键排序与缩进规则。
- `src/documents.rs`：Rust Mermaid → SVG，resvg 图片栅格化、svg2pdf 矢量 PDF、pulldown-cmark / ironpress Markdown PDF；无需外部浏览器渲染进程。字体使用本机字体库，支持中文。
- `assets/`：12 个内置 Mermaid 模板、工具示例和应用图标；没有可执行脚本。
- `build.rs` / `assets/devkit.rc`：将 `assets/devkit.ico` 编译到 Windows EXE 的资源 1，供资源管理器和 GPUI 窗口使用；Debug、Release 均包含图标。
- `vendor/accesskit_windows/`：固定版本的 Windows 无障碍适配器补丁，将已销毁窗口的坐标查询转换为 UI Automation 的元素失效错误，保留上游许可证和原生回归。
- `vendor/gpui-pre-windows/`：固定版本的 Windows 平台生命周期补丁，在窗口销毁前释放原生资源，并避免重复销毁及退出后焦点回调。

主要 Rust 库：jsonschema、serde_yaml_ng、toml、roxmltree、markup_fmt、malva、dprint-plugin-typescript、similar，以及 RustCrypto 的 sm2 / sm3 / sm4。嵌入 HTML 的脚本仅作为文本交给 Rust 解析器格式化，不会执行；原 HTML 格式化器无法解析的嵌入语法同样保留原文。

数据库的连接配置按驱动使用带类型标签的数据，各驱动实现自己的会话、命令执行与取消操作。连接列表和任务回调复用通用生命周期，编辑器语言与连接字段由驱动决定；Redis 使用整数数据库编号，MongoDB 单独保存认证库，Elasticsearch 不保存数据库名。新驱动取消或网络故障后丢弃整个后台运行时/连接，服务端明确拒绝的命令允许修正后继续执行；不自动重放写入。

MongoDB 使用一个后台执行线程的 Tokio 运行时，让驱动监控在命令线程空闲时继续处理心跳和连接池事件；不能随命令等待暂停运行时，否则流式监控会在空闲后超时。Redis 和 Elasticsearch 保持各自的当前线程运行时。

NoSQL 数据编辑复用公共暂存/提交生命周期，使用完整文档或键值行模型，隐藏并发令牌并标记不可修改的标识列。MongoDB 保存 canonical Extended JSON 并以 findAndModify 原子校验原文档；ES 使用 `_seq_no` / `_primary_term` 条件写入；Redis 使用 DUMP 指纹与 Lua 临时键构造/替换，保留 TTL 和 stream 消费者组状态。每个记录独立提交；统一结果区分全部成功、未写入、部分成功和结果未知。部分成功及未知结果在 UI 中锁住再次提交，核对并清除暂存后才能刷新，不能按 SQL 整批回滚语义处理。

兼容回归保留了 53 个原实现样本，另有 120 个 HTML 对照样本及 34 个 Mermaid 语法/内容样本。HTML 对照包含原版的成功/失败行为和嵌入脚本/样式。33 个 HTML 排版差异已用浏览器核对 DOM 与保留内容。完整范围、修复及限制见 [验收记录](ACCEPTANCE.md)。
