# DevKit

[English](README.md) | [简体中文](README.zh-CN.md)

本地优先的开发者桌面工作台，使用 Rust 和 GPUI Kit 构建，提供开发工具、格式转换、文本编辑、数据库管理和 API 测试。

![DevKit 工具起始页，展示 JSON 格式化和其他六个工具的快捷入口](docs/screenshots/devkit-workspace.zh-CN.png)

项目仓库：[kse-music/dev-kit](https://github.com/kse-music/dev-kit)

版本发布与下载：[DevKit Releases](https://github.com/kse-music/dev-kit/releases)

## 功能

| 模块 | 当前能力 |
| --- | --- |
| 开发 | JSON 格式化、JWT 结构解析（不验签）、Mermaid 12 种内置模板及 SVG、PNG、JPEG、PDF 导出 |
| 转化器 | YAML、TOML、Properties、JSON、XML 互转，Base64 / Base64URL 编解码 |
| 文本 | 文本比较、Markdown 实时预览与 PDF 导出 |
| 数据库 | MySQL / MariaDB、PostgreSQL、人大金仓 KingbaseES、达梦 DM8、SQLite 本地文件、MongoDB、Redis、Elasticsearch 连接与命令执行；目录浏览、SQL 表设计与管理、MongoDB 集合与索引管理及 JSON 导入导出、分页、界面增删改与暂存提交、SQL 事务提交、连接分组 |
| API | HTTP/HTTPS 请求、环境变量、历史、JSONPath/XPath 断言、项目与服务文件夹、批量执行，以及 Talend v6、Postman v2.1、OpenAPI 3.1 和 HAR 1.2 集合导入导出 |
| 工作台 | 工具起始页与快捷打开、独立数据库和 API 工作区、多标签、草稿保留与手动恢复、深浅主题、后台任务与取消 |
| 设置与模型 | 主题、简体中文与英文界面选项、可调侧栏宽度和字号、使用 OpenAI Chat Completions 接口的远程模型，以及本地 Codex 和 Claude Code 配置 |

API 操作和集合格式见 [API 使用说明](docs/API.md)。

## 快速开始

v0.8.1 及更早版本仍从旧地址检查更新。v0.9.0 发布后，请从[本仓库的发布页](https://github.com/kse-music/dev-kit/releases)手动下载并升级一次，后续版本将从这里检查更新。

发布工作流默认构建 Windows x64，手动运行可选 Linux x64 及 Intel 和 Apple Silicon 两种 macOS 包。源码构建和桌面交互验收以 Windows 为主。平台包和发布操作见[开发指南](docs/DEVELOPMENT.md#正式版本)。

### 环境要求

- Rust MSVC 工具链，支持 Rust 2024 edition。
- Visual Studio C++ 桌面开发工作负载及 Windows SDK。

桌面应用的构建和运行不需要 Node.js、浏览器或 JavaScript 运行时。`gpui-kit` 固定为 `0.9.1`，依赖版本由 `Cargo.lock` 锁定。

### 从源码运行

```powershell
git clone https://github.com/kse-music/dev-kit.git
cd dev-kit
cargo run --release --locked
```

仅构建可执行文件：

```powershell
cargo build --release --locked
.\target\release\devkit.exe
```

本地生成 `setup.exe` 和便携 ZIP 的命令见[本地构建 Windows 安装包](docs/DEVELOPMENT.md#本地构建-windows-安装包)。

日常使用建议运行 Release 版本，Debug 版本用于开发调试。字体使用本机字体库，中文显示和导出需要系统中有可用的中文字体。

## 数据与联网

工具草稿、数据库连接和已保存查询、API 请求与历史、模型配置及工作台偏好保存在 SQLite 数据库 `workspace.sqlite3`。默认使用系统用户配置目录，可在「设置 → 偏好设置 → 数据与存储」更改。每次保存会在同一事务中提交相关记录。JWT 草稿、数据库连接密码、模型 API Key、API 请求定义、输出和执行历史均以明文保存。请像保管凭据一样保管工作区文件及其备份。数据库查询结果、API Cookie 会话和私密环境变量值仅保留在当前进程中。

数据库操作访问用户配置的服务器。API 发送及 URL 导入仅在用户操作后访问所填地址。Markdown 和 HTML 预览明确引用的远程图片会按地址加载。Windows x64 安装版默认在启动时查询 GitHub Releases，可在「设置 → 关于」关闭自动检查或手动检查更新。其余工具转换和计算在本机执行。数据保存和联网行为见[使用指南](docs/USAGE.md#数据与联网)。

## 项目结构

```text
dev-kit/
├── assets/          # 图标、工具示例与 Mermaid 模板
├── docs/            # 使用、架构、开发及验收文档
├── examples/        # 可复用的 Rust 验收入口
├── src/             # 应用、原生工具、数据库及界面实现
├── tests/           # 集成测试与可提交的合成测试样本
├── website/         # 使用 Vue 和 VitePress 构建的产品网站和用户指南
├── .work/           # 本地临时脚本、日志和验收产物（Git 忽略）
├── AGENTS.md        # 代码协作与临时产物约定
├── LICENSE          # DevKit 的 MIT 许可证
├── Cargo.toml
├── Cargo.lock
└── build.rs
```

## 开发与文档

常规检查：

```powershell
cargo fmt --check
cargo check --all-targets --locked
cargo test --all-targets --locked
```

- [产品网站](docs/DEVELOPMENT.md#产品网站)的本地预览、构建和文档维护。
- [使用指南](docs/USAGE.md)：工具能力、快捷键、数据库操作及数据保存。
- [开发指南](docs/DEVELOPMENT.md)：环境、验证方法、数据库验收、临时目录及提交范围。
- [架构说明](docs/ARCHITECTURE.md)：模块职责、依赖及扩展边界。
- [协作约定](AGENTS.md)：后续修改和自动化协作遵循的规则。

## 许可证

DevKit 采用 [MIT 许可证](LICENSE) 开源。第三方依赖、[仓库内的第三方源码](vendor/)和[数据库图标](assets/database-icons/README.md)沿用各自的许可，商标归各自所有者所有。
