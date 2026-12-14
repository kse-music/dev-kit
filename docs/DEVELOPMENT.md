# 开发指南

本文所有命令均在仓库根目录执行。目录及模块职责见[架构说明](ARCHITECTURE.md)，代码协作规则见根目录 [AGENTS.md](../AGENTS.md)。

## 开发环境

使用支持 Rust 2024 edition 的 Rust MSVC 工具链，并安装 Visual Studio C++ 桌面开发工作负载及 Windows SDK。构建命令见[快速开始](../README.zh-CN.md#快速开始)。

`gpui-kit` 固定为 `0.9.1`，配套 GPUI 版本由 Kit 管理。`Cargo.lock` 必须提交；日常构建与验证使用 `--locked`，只有主动升级依赖时才更新锁文件。桌面应用的构建和运行不需要 npm 或 JavaScript 构建链。

Windows 平台使用两处 `[patch.crates-io]` 固定版本补丁：[gpui-pre-windows 0.3.12](../vendor/gpui-pre-windows/README.md) 在原生窗口销毁前释放关联资源、停止退出期间的焦点回调，并避免重复销毁；[accesskit_windows 0.34.0](../vendor/accesskit_windows/README.md) 将窗口销毁后的迟到坐标查询转换为元素失效错误，避免跨 COM 边界 panic。补丁不升级 GPUI 配套版本，窗口退出保留数据库提交保护和未提交修改确认。来源、差异及移除条件见各补丁说明。

## 本地构建 Windows 安装包

在 Windows x64 的 PowerShell 中，从仓库根目录运行以下命令。

```powershell
.\packaging\windows\build.ps1
```

脚本读取 Cargo 版本，编译锁定依赖的 Release，默认将 `DevKit-v<版本>-windows-x64-setup.exe`、`DevKit-v<版本>-windows-x64.zip` 和 `SHA256SUMS` 写入 `dist/`。手动发布 Windows x64 版时，将这三个文件一起上传为 Release 附件。校验清单只包含本次打包的两个文件。

脚本在 `PATH` 和 NSIS 默认安装目录查找编译器。使用自定义安装位置时，通过 `-MakeNsis` 指定编译器路径。复用已编译的 Windows x64 程序时，通过 `-Binary` 指定 `devkit.exe`。 [NSIS 3 下载](https://nsis.sourceforge.io/Download)

安装器按当前用户安装。向导可以选择安装目录，首次默认使用 `%LOCALAPPDATA%\Programs\DevKit`，覆盖升级会预填上次的目录。安装后会创建开始菜单快捷方式和「已安装的应用」卸载条目。完成页可勾选「创建桌面快捷方式」，默认不勾选。覆盖升级请先关闭 DevKit，跳过该选项会保留已有的桌面快捷方式。卸载移除安装器写入的程序文件和快捷方式，工作区数据由 DevKit 管理。Windows Release 从资源管理器或快捷方式启动时只打开应用窗口，Debug 构建可在控制台查看日志。

## 正式版本

[`DevKit release` 工作流](../.github/workflows/release.yml) 默认构建 Windows x64，手动运行可增选 Linux x64 和两种架构的 macOS 包。工作流使用 GitHub 自动提供的 [`GITHUB_TOKEN`](https://docs.github.com/en/actions/tutorials/authenticate-with-github_token)。准备和构建任务仅有 `contents: read` 权限，只有发布任务使用 `contents: write` 将安装包发布到当前仓库。

1. 在源码仓库更新 `Cargo.toml` 和 `Cargo.lock` 中的应用版本，并将提交合并到默认分支。
2. 在 Actions 的「DevKit release」中点 **Run workflow**，按需填写发布说明，并勾选 **Build Linux package**、**Build macOS packages**。发布说明留空时使用版本号。所有选中的包构建成功后，从默认分支运行的任务会把包和 `SHA256SUMS` 上传到 [dev-kit](https://github.com/kse-music/dev-kit/releases) 的 Release 草稿。新建草稿时，目标提交与本次构建使用的提交一致。在 Releases 页面确认附件后即可公开。其他分支的手动运行可以从 Artifacts 下载候选包。
3. 也可以直接推送 `v<版本>` 标签，自动公开默认的 Windows 包。标签中的版本须与 Cargo 一致。

上传中断后，从同一提交以相同的平台选项重跑。已公开的同名版本保留原有附件。

各平台的发布包都附带仓库根目录的 [MIT 许可证](../LICENSE)。Windows 安装目录中的文件名为 `DevKit-LICENSE.txt`，便携 ZIP 和 Linux 压缩包使用 `LICENSE`。Linux 的 DEB 和 AppImage 将文件放在 `usr/share/doc/devkit/copyright`，macOS 应用包放在 `Contents/Resources/LICENSE`。

| 目标 | 附件 |
| --- | --- |
| Windows x64 | `-setup.exe` 安装器和便携 ZIP。安装器使用与本地相同的 NSIS 脚本。发布工作流会验证安装、静默覆盖升级和卸载 |
| Linux x64 | `.deb`、AppImage、`tar.gz`。构建基线为 Ubuntu 24.04，运行需要桌面环境和 Vulkan 驱动。用 `sudo apt install ./DevKit-v<版本>-linux-x64.deb` 安装 DEB |
| macOS Intel 和 Apple Silicon | 每种架构各有一份 DMG 和应用 ZIP。打开 DMG 后将 `DevKit.app` 拖到「应用程序」。应用包使用 ad hoc 签名，未经过 Apple 公证 |

Linux 主窗口、命令列、脚本和数据传输窗口优先使用 DevKit 标题栏。分别在 X11 和 Wayland 下检查每个窗口顶部只有一条标题栏，拖动、双击最大化、还原和边缘缩放正常。若桌面强制使用系统标题栏，DevKit 会隐藏自绘标题栏。检查关闭按钮仍会阻止关闭正在执行任务的窗口，并在放弃未保存的修改前提示确认。

macOS 打包时，`codesign` 输出 `replacing existing signature` 表示正在替换已有签名。脚本按照签名后的打包目录大小为 DMG 分配容量，并额外预留 64 MiB。若复制到 `/Volumes/DevKit` 时提示空间不足，可对照日志中的目录大小、镜像容量和构建机剩余空间排查。

若 `hdiutil create` 报告 `Resource busy`，脚本会依次等待 2、4、6、8 秒后重试，最多尝试 5 次。其他错误会直接中止打包。只有签名验证和 DMG 校验都通过后，脚本才会将 ZIP 和 DMG 移入输出目录。

在 Intel 和 Apple Silicon 的 Mac 上分别验收实际 DMG。检查 Finder 和 Dock 的 DevKit 图标，检查普通窗口和最大化时原生红黄绿按钮与标题栏标识的间距，再验证进入全屏时标识靠左、退出时按钮留位恢复。

「设置 → 关于」显示 Cargo 中的应用版本，并按语义化版本与 GitHub 的最新公开正式 Release 比较。浏览器打开发布页后可选择适合当前平台的包。

## 验证

日常改动按 [AGENTS.md](../AGENTS.md#4-测试与验收) 选择检查和定向测试。需要全量验证时，可在本地运行以下命令。

```powershell
cargo fmt --all -- --check
cargo check --all-targets --locked
cargo test --all-targets --locked
```

修改无障碍补丁时，在 Windows 上另执行原生句柄生命周期回归；它创建并销毁独立的隐藏测试窗口，不读取用户工作空间：

```powershell
cargo test --manifest-path vendor/accesskit_windows/Cargo.toml --lib --target-dir target retained_provider_returns_element_not_available_after_window_destruction
```

只有明确要求打包，或确实需要进行 Release 验收时，才执行 `cargo build --release --locked`，并按需实测。仅文档或忽略规则变更时，按影响检查相对链接、路径引用或 Git 忽略范围。

可按范围执行的回归：

```powershell
# 原生工具输入与输出
cargo test --test native_regression --locked

# 12 种 Mermaid 模板与图片、PDF 导出
cargo test --lib documents::tests::document_exports_and_all_templates --locked

# GPUI 虚拟窗口验证按钮和应用内确认，测试平台模拟系统文件选择框返回路径或取消
cargo test --bin devkit --locked

# API 断言、导入导出及数据保护
cargo test --lib api:: --locked

# API 回环 HTTP/HTTPS 服务：真实请求字节、文件、Cookie、取消与批量执行
cargo test --test api_integration --locked

# NoSQL 回环协议服务：MongoDB 游标、Redis RESP、ES HTTP、取消及写入不重试
cargo test --test nosql_integration --locked

# NoSQL 界面增删改契约、并发冲突、部分成功及结果未知
cargo test --test nosql_editing --locked

# API 原生处理器、虚拟窗口、文件对话框及旧结果失效
cargo test --bin devkit api::tests --locked

# 1,000 和 5,000 条请求的请求树搜索、展开与滚动
cargo test --bin devkit api_large_request_tree_latency --locked -- --ignored --nocapture --test-threads=1

# 100、1,000 和 5,000 条请求的批量计划生成、确认列表首帧和勾选后重绘
cargo test --release --locked --bin devkit api_batch_confirmation_latency -- --ignored --nocapture --test-threads=1
```

合成样本保存在 `tests/fixtures/` 并随仓库提交，其中的密钥和密文仅用于测试。文档测试和 GPUI 流程会将可复核产物分别写入 `.work/native-document-qa/` 和 `.work/native-ui-qa/`。涉及系统窗口行为时，使用下方的独立桌面验收入口。

API 测试只绑定 `127.0.0.1` 随机端口，不访问业务接口；`tests/fixtures/api-tls-identity.json` 是合成、自签名、不受信任的 TLS 身份，仅用来验证拒绝不受信任证书。测试不安装证书或修改系统信任库。`tests/support/api_server.rs` 同时供集成测试和手工验收入口使用。受限沙箱若禁止回环连接，需在允许本地网络的环境执行；不能把沙箱网络失败写成目标行为已验证。

工作区文件和备份包含明文 JWT 草稿、数据库连接密码、模型 API Key、API 请求定义、输出和执行历史。测试使用隔离的临时工作区和合成数据。

### 真实数据库验收

SQLite 文件和界面验收随常规测试运行，使用临时目录中新建的数据库。可用 `cargo test --all-targets --locked sqlite` 单独运行。需要数据库服务器的实库测试默认标记为 `ignored`，不会随常规测试访问服务器。它们会创建、修改和删除测试表，只能连接专门创建、可丢弃的测试数据库，不得使用日常或生产数据库。

通过进程环境变量提供配置，各驱动使用以下前缀和字段：

| 前缀 | 字段 |
| --- | --- |
| `DEVKIT_TEST_MYSQL_` | `HOST`、`PORT`、`USER`、`DATABASE`、`PASSWORD`、`OTHER_DATABASE` |
| `DEVKIT_TEST_MARIADB_` | `HOST`、`PORT`、`USER`、`DATABASE`、`PASSWORD`、`OTHER_DATABASE` |
| `DEVKIT_TEST_POSTGRES_` | `HOST`、`PORT`、`USER`、`DATABASE`、`PASSWORD`、`OTHER_DATABASE` |
| `DEVKIT_TEST_KINGBASE_` | `HOST`、`PORT`、`USER`、`DATABASE`、`OTHER_DATABASE`、`PASSWORD` |
| `DEVKIT_TEST_SQLSERVER_` | `HOST`、`PORT`、`USER`、`PASSWORD`、`DATABASE`，`TLS` 可选 |
| `DEVKIT_TEST_ORACLE_` | 同上，`DATABASE` 填写服务名，需安装 Oracle Client 18.1 或以上版本 |
| `DEVKIT_TEST_DAMENG_` | `HOST`、`PORT`、`USER`、`PASSWORD`，可选 `SCHEMA` 和 `TLS`（`true` 或 `false`） |
| `DEVKIT_TEST_MONGODB_` | `HOST`、`PORT`、`USER`、`DATABASE`、`AUTH_DATABASE`、`PASSWORD`、`TLS` |
| `DEVKIT_TEST_REDIS_` | `HOST`、`PORT`、`USER`、`DATABASE`、`PASSWORD`、`TLS`；Redis 集成测试可设置 `MODE` 为 `standalone`（默认）、`cluster` 或 `sentinel`，哨兵模式还需填写 `SERVICE` 主服务名。单机或哨兵可另设 `OTHER_DATABASE`，用第二个独立可丢弃的库验证同名键的读写隔离 |
| `DEVKIT_TEST_ES_` | `HOST`、`PORT`、`USER`、`PASSWORD`、`TLS` |

例如，MySQL 主机变量名为 `DEVKIT_TEST_MYSQL_HOST`。`DATABASE` 和 `OTHER_DATABASE` 必须是两个独立的可丢弃数据库，测试账号需能连接并在其中创建、读写及删除测试表。当前 MySQL 和 PostgreSQL 的实库测试使用 `tls: false`；不要把这些变量指向需要保护的远端数据库。测试直接读取环境变量，不会自动加载 `.env` 文件。MySQL 的库管理验收还需测试账号能创建和删除临时数据库。用 `cargo test --locked --bin devkit mysql_menus_ -- --ignored` 运行 MySQL 右键菜单、视图、筛选及 SQL 选区执行的界面验收。

使用有权查看系统目录的测试账号，运行 `cargo test --locked --test database_integration postgres_and_mysql_system_objects_catalogs -- --ignored`，可核对 PostgreSQL 和 MySQL 的系统库、模式分类与 PostgreSQL 模板库的连接状态。运行 `cargo test --locked --bin devkit query_database_picker_changes_live_session_and_restores_draft -- --ignored` 可验证开关、查询页选项与实际切库。

MariaDB 和 KingbaseES 分别使用 `DEVKIT_TEST_MARIADB_` 和 `DEVKIT_TEST_KINGBASE_` 配置两个可连接的自建测试库。执行 `cargo test --locked --bin devkit mariadb_system_objects_live -- --ignored` 或 `cargo test --locked --bin devkit kingbase_system_objects_live -- --ignored` 验证目录、右键开关和查询选项。金仓用例需要账号可查看 `security` 库，并在所选业务库中可查看 `public` 与 `sys_catalog` 模式。可设置 `DEVKIT_TEST_KINGBASE_SCHEMA`，额外检查指定的自建模式在两种开关状态下均可见。

验收 PostgreSQL 初始数据库时，在独立实例上准备一个与测试用户名同名的库和另一个可连接的测试库。将 `DEVKIT_TEST_POSTGRES_DATABASE` 分别设为空字符串和另一个库名，各运行一次 `cargo test --locked --bin devkit postgres_optional_database_tests_and_opens_the_chosen_database -- --ignored`。用例点击“测试连接”，再保存并打开连接，通过 `current_database()` 核对实际库名。在独立 KingbaseES 实例上，使用 `DEVKIT_TEST_KINGBASE_` 前缀的同名变量并运行 `cargo test --locked --bin devkit kingbase_tests_and_opens_the_chosen_database -- --ignored`，可验证 KingbaseES 入口。

要回归金仓目录权限函数的兼容问题，在独立 PostgreSQL 实例的新建测试库中执行 [金仓目录测试脚本](../tests/fixtures/kingbase-catalog.sql)，将上述 `DEVKIT_TEST_KINGBASE_` 变量指向该库并运行同一 KingbaseES 用例。脚本提供 `sys_catalog` 目录视图，权限函数保留在 `pg_catalog`，用例会打开连接并展开数据库和 `public` 模式。

设置独立测试连接后，分别执行 `cargo test --locked --test sql_server_oracle_connection sql_server_login_and_browse -- --ignored --exact` 或 `cargo test --locked --test sql_server_oracle_connection oracle_login_and_browse -- --ignored --exact`，验证登录、中文、NULL、二进制值、空结果列名、数据库或服务与模式目录。`TLS` 使用 `true` 或 `false`，默认 `false`。在获准信任自签名证书的独立 SQL Server 实例上可同时设置 `DEVKIT_TEST_SQLSERVER_TLS=true` 和 `DEVKIT_TEST_SQLSERVER_TRUST_SERVER_CERTIFICATE=true`。

Oracle 模式工作台使用同一组测试配置。运行 `cargo test --locked --bin devkit oracle_schema_folders_queries_and_session -- --ignored` 验证服务和模式目录、查询所属模式、执行计划原文与网格、当前模式、Chat2DB 入口与查询保存。账号需能使用 `EXPLAIN PLAN` 和 `DBMS_XPLAN.DISPLAY`。驱动按本次生成的唯一标识清理计划记录。

Oracle 写入验收应登录可丢弃的独立模式，并将 `DEVKIT_TEST_ORACLE_WRITE_SCHEMA` 设为这个模式的用户名。模式需有建表、视图、物化视图、函数和触发器的权限，以及可用的表空间限额。运行 `cargo test --locked --test oracle_schema_workflows -- --ignored`，核对对象定义、表设计、行编辑与事务、三种文件格式的往返、表复制和 SQL 转储恢复。用例用唯一名称创建对象并在结束时清理。

使用同一组 SQL Server 测试变量，执行 `cargo test --locked --bin devkit sql_server_schema_folders_open_functions_and_save_scoped_queries -- --ignored`，可验证四个系统库和内置模式的显示开关、读取系统函数定义、按模式打开已保存查询，以及跨模式保存同名查询。该用例需要能查看 `sys.fn_varbintohexstr` 的定义。

达梦实库验收使用独立的测试实例。设置测试进程的达梦环境变量后，执行 `cargo test --locked --test dameng_connection dameng_login_and_read_only_query -- --ignored --exact` 验证登录、中文、NULL 与空结果集的列名。执行 `cargo test --locked --bin devkit dameng_opens_schemas_and_browses_catalog_rows -- --ignored` 验证打开连接后显示模式，展开 SYS 后可浏览系统表、视图、分页数据及列结构。该项需要对 SYS 目录有读取权限。可用 `dameng_catalog_features` 验证系统目录、Chat2DB 元数据和执行计划。仅在已授权创建和清理测试模式时运行 `cargo test --locked --test dameng_connection dameng_disposable_objects -- --ignored --exact`。该用例新建唯一模式，验证表设计、事务、文件传输及对象管理，并检查清理结果。

准备好 MySQL 和 PostgreSQL 的环境变量和临时数据库后执行：

```powershell
cargo test --test database_integration --locked -- --ignored
cargo test --bin devkit --locked -- --ignored
```

单独验收 PostgreSQL 表的 CSV、TSV 和 Excel 导入导出时，使用两份新建的可丢弃 PostgreSQL 数据库。测试从对象列表打开右键菜单，验证跨库整表往返、Excel 类型和精度、重复键回滚及导出失败保留原文件。

```powershell
cargo test --bin devkit --locked browser::transfer::tests -- --ignored
```

单独验收 MySQL 或 MariaDB 的三种表文件格式时，配置可新建和删除测试库的独立实例。这两个用例覆盖对象列表、整表往返、取消和重复键回滚。界面用例还检查不支持事务的表引擎。

```powershell
cargo test --bin devkit --locked mysql_table_files_use_object_list_menus_and_roll_back_errors -- --ignored
cargo test --test database_integration --locked mysql_navicat_catalog_filters_copies_transfers_and_dumps -- --ignored
```

端口、账号、密码及数据库实例的数据目录仅保存在本机，辅助启动脚本、凭据文件和日志统一放入 `.work/<任务名>/`，不得提交。

NoSQL 的 `TLS` 填写 `true` 或 `false`，无认证时 `USER`/`PASSWORD` 可留空；`nosql_editing` 的真实验收也允许省略这两个变量。MongoDB 的 `DATABASE`、Redis 的整数 `DATABASE` 及 ES 实例同样必须独立可丢弃。测试创建随机名称的集合/键/索引，验证写入、查询并删除；Redis 测试键另设 60 秒过期，测试中断后仍应检查遗留的合成数据。准备后执行 `cargo test --test nosql_integration --locked -- --ignored` 和 `cargo test --test nosql_editing --locked -- --ignored`；后者通过浏览/提交契约验证完整界面写入链路，其中 Redis 会实际执行 Lua 脚本。普通测试只访问自行绑定的 `127.0.0.1` 随机端口，不连接真实数据库；受限沙箱若禁止回环连接，需要在允许本地网络的环境运行。

### 可复用验收入口

`examples/` 中的入口属于长期维护的开发工具，需要随仓库提交并接受常规编译检查。它们与一次性临时脚本分开管理：

```powershell
# 启动真实 Windows 工作台，使用隔离的临时工作空间，默认展示工具工作区起始页
cargo run --example native_dialog_qa --locked

# API 桌面验收：独立临时工作空间、本地合成服务与预置项目；启动后点击 API
# 会打开真实窗口；仅在用户告知屏幕可用后运行
cargo run --example native_dialog_qa --locked -- --api

# 以最小支持尺寸 1050×700 检查 API 布局
cargo run --example native_dialog_qa --locked -- --api --compact

# 三种 NoSQL 界面验收：内置独立合成服务和临时工作空间，不访问日常数据库
# 全部开发和自动化验证完成后，再统一使用 computer-use 检查增删改和提交保护
cargo run --example native_dialog_qa --release --locked -- --nosql --compact

# 真实 NoSQL 桌面验收：先配置上表 DEVKIT_TEST_*，只使用可丢弃的数据库
# 在界面中填写测试密码。点击保存后，密码以明文写入隔离的工作区。
cargo run --example native_dialog_qa --release --locked -- --real-nosql --compact

# 真实 MySQL/PostgreSQL 桌面回归：使用独立 DATABASE/OTHER_DATABASE
# 先配置 DEVKIT_TEST_MYSQL_* / DEVKIT_TEST_POSTGRES_*，密码在界面填写
cargo run --example native_dialog_qa --release --locked -- --real-sql --compact

# 对已提交的合成输入生成离线对照结果
New-Item -ItemType Directory -Force .work/acceptance-probe | Out-Null
cargo run --example acceptance_probe --locked -- tests/fixtures/native-tools.json .work/acceptance-probe/results.json .work/acceptance-probe/exports
```

原生窗口入口使用独立工作空间，不读取或覆盖用户草稿；导入、保存及导出时，把人工选择的文件也放在 `.work/<任务名>/`。PDF 内容和布局需要检查时，提取文本并渲染页面复核，脚本及结果留在该目录。

## 产品网站

[`website/`](../website/) 是独立的 npm 项目。首页使用 Vue 3 和 TypeScript，VitePress 通过 Vite 将首页和文档一起构建为静态页面。仅开发网站时需要 Node.js 22.13 或更高版本。

```powershell
npm --prefix website ci
npm --prefix website run dev
```

打开终端输出的本地地址。中文首页和快速上手分别在 `/` 和 `/docs/`，英文入口在 `/en/` 和 `/en/docs/`。文档搜索使用浏览器内的本地索引。下载按钮指向 [GitHub Releases](https://github.com/kse-music/dev-kit/releases)，无需在网站里维护版本号。

- 首页内容和工作区示例在 [Home.vue](../website/src/Home.vue)。示例使用合成数据，不连接数据库或发送请求。
- 中文完整指南使用 [USAGE.md](USAGE.md) 和 [API.md](API.md)。[章节映射](../website/.vitepress/guides.mts)在启动开发服务或构建时按标题拆分指南，同时复制仓库图标和两张产品截图。修改源文档或图片后重启开发服务。变更二、三级标题时同步检查章节映射。
- `website/src/docs/` 下仅手写 [index.md](../website/src/docs/index.md)。其余中文章节和 `website/src/public/media/` 都由构建生成，英文快速上手和隐私说明在 [src/en/docs/](../website/src/en/docs/) 中维护。

停止开发服务后可验证和预览静态产物。

```powershell
npm --prefix website run build
npm --prefix website run preview
```

构建会检查 TypeScript 类型、双语首页、站内链接、锚点、静态资源和搜索索引。预览时检查桌面与手机布局、切换语言和外观、搜索并跳转到具体章节。部署时仅使用 `website/dist/` 的内容，托管在站点根路径，支持目录 `index.html` 与深层 `.html` 直达，未匹配的路径返回 `404.html` 和 HTTP 404。以上命令不会发布网站。

## 文档与临时产物

- `README.md` 为默认英文入口，`README.zh-CN.md` 为简体中文版。两版同步维护项目介绍、快速开始、目录和文档入口，详细说明放入 `docs/`。`AGENTS.md` 保留在根目录，使约定覆盖整个仓库。
- 一次性验证脚本、截图、日志、导出文件、备份、临时数据库和调查报告统一放入 `.work/<任务名>/`。不要在根目录、`src/`、`tests/` 或 `examples/` 散放临时文件。
- `.work/` 整体被 Git 忽略，不添加 `.gitkeep`，不强制提交其中的文件。新克隆的仓库可以按需创建此目录。
- 需要长期维护的自动化回归和合成样本仍放在 `tests/`；可复用的 Rust 开发入口放在 `examples/`。经确认有长期价值的一次性脚本，整理后再纳入对应的正式目录并补充说明。
- Cargo 编译产物仍由 Cargo 写入 `target/`；运行期自动清理的文件仍使用系统临时目录。这两类文件无需人为搬入 `.work/`。
- 清理前核对绝对路径、目录链接、用途及关联进程；只清理本任务确认无用的产物，不递归跟随目录链接，不删除其他任务或持久数据。

## Git 提交范围

应提交应用源码、`Cargo.toml`、`Cargo.lock`、`build.rs`、`assets/`、`tests/`、`examples/`、`docs/`、`website/` 源码及其 `package-lock.json`、`README.md`、`README.zh-CN.md`、`AGENTS.md` 和 `.gitignore`。

`.gitignore` 排除 `target/`、`dist/`、`.work/`、依赖缓存、机器本地设置、环境变量文件、私钥、日志、备份和编辑器/系统临时文件。`.env.example` 及 `.env.*.example` 可作为无敏感值的配置样例提交；不要将真实账号或密码写入样例。

提交前核对：

```powershell
git status --short --untracked-files=normal
git diff --check
git diff --cached --check
git diff --cached --stat
git diff --cached
git ls-files --cached --ignored --exclude-standard
```

最后一条应无输出；`.gitignore` 不会自动移除已经跟踪的文件。如果出现输出，先确认文件用途，再仅从索引移除不应提交的内容，保留本地数据。核对暂存差异时，确认没有用户工作空间、真实连接配置、密码、私钥、访问令牌或临时产物。项目 GitHub 地址为 [kse-music/dev-kit](https://github.com/kse-music/dev-kit)。
