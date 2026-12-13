# 架构说明

DevKit 使用 Rust 和 GPUI Kit 构建原生桌面工作台。工具计算、格式化、Mermaid 及文档导出均由 Rust 实现，构建和运行不依赖 Node.js、浏览器或 JavaScript 运行时。

## 工作台与模块的边界

- `src/ui/mod.rs` 中的 `Workbench` 是 GPUI 窗口的根实体，协调模块切换、焦点、全局快捷键和窗口生命周期。`src/ui/close.rs` 处理退出确认、执行历史和最终保存。退出和安装更新共用数据库操作与未保存编辑的检查。
- `ToolState`、`ApiState` 和 `DatabaseState` 分别持有工具、请求和数据库的状态。`SettingsState` 管理设置导航、控件订阅和快捷键录入，其中的 `ModelSettings` 负责模型表单、连接测试和本地 CLI 操作。`Updates` 管理版本检查和下载任务。
- `ToolView`、`ApiView` 和 `DatabaseView` 渲染时只读借用所属模块的状态，按需接收主题、快捷键和布局等信息。`ToolActions`、`ApiActions` 和 `DatabaseActions` 在处理事件时临时借用对应模块的可变状态和所需的工作台资源。控件订阅和异步回调通过 `Context<Workbench>` 接入窗口，回调执行时重新获取模块状态。
- 新增交互时，将保存、执行等规则放在可独立测试的模块代码中。事件处理负责读取控件和显示结果，跨模块操作、窗口生命周期及工作区写入由工作台协调。
- `src/ui/workspace.rs` 通过 `workspace_snapshot()` 汇总工具草稿、数据库和 API 的快照。API 操作已准备好待提交数据时使用 `workspace_snapshot_with_api()`，避免重复构造。提交成功后由发起操作的模块应用结果。工作台统一协调目录切换和冲突恢复。

## 模块职责

- `src/main.rs` 启动桌面程序。Cargo 从 `src/core/lib.rs` 加载 `devkit` 核心库，供桌面程序、集成测试和示例引用。
- `src/ui/tools/state.rs` 管理标签、草稿恢复和后台线程，关闭标签或销毁状态时取消相应任务。`src/ui/tools/actions.rs` 处理执行结果，按标签标识和任务代次过滤过期回调。后台线程意外退出时，当前任务结束并在标签内显示错误。
- `src/ui/image_http.rs` 为文档预览提供 GPUI 图片下载客户端。
- `src/ui/about.rs` 检查 GitHub 正式版本，更新偏好随应用配置保存。Windows x64 安装版通过注册的可执行文件路径判断应用内安装资格。`src/ui/about/update.rs` 下载与发布版本匹配的安装包，报告进度并校验大小与 SHA-256。确认安装且工作区保存后，Windows 交接脚本等待原进程退出，在原目录运行 NSIS 更新，成功后启动新版并清理临时安装包。
- `src/core/preferences/shortcuts.rs` 定义快捷键默认值和冲突校验。`src/ui/shortcuts.rs` 在设置中录入按键，保存成功后替换工作台的 GPUI 绑定。自定义按键保存在工作区数据库中。
- `src/ui/tools/start.rs`：工具工作区没有页签时显示的起始页，通过 JSON 主卡和六张工具卡片进入对应编辑页。工具页签仅存在于当前运行中。工作区按工具保存最近草稿，手动打开工具时载入草稿并重新计算结果。
- `src/core/catalog.rs`：工具目录、选项与动作契约。
- `src/core/workspace/mod.rs` 定义工作区模型。`src/core/workspace/store.rs` 在首次保存时按 `src/core/workspace/schema.sql` 初始化 SQLite 数据库。打开时校验数据库标识和结构版本。变更在事务中提交，修订号用于检测多实例的保存冲突。工作台在界面线程捕获保存时的快照，在后台串行提交工作区变更。手动保存、退出和数据目录切换共用同一修订号。手动保存取代排队中的草稿写入。普通写入失败时，工作台重新安排被中断的草稿保存。写入期间产生的新草稿会在本次提交结束后保存。发生版本冲突时，后台准备合并方案，用户确认后再提交并重新载入。
- 同一工作区版本内，旧连接配置可能缺少新增的开关。读取时缺省的 `show_system_objects` 和 SQL Server 的 `trust_server_certificate` 均按 `false` 处理，保留已保存的显式值。启动读取不会改写原文件。字段类型错误时仍阻止写入，错误提示区分数据库连接和远程模型配置，不显示配置内容。
- JWT 草稿与其他工具草稿一样以 JSON 写入 `tool_memory.last_draft`。打开工具后从草稿重新计算解析结果。JWT 草稿、数据库连接密码和模型 API Key 以明文保存在 `workspace.sqlite3` 中。
- `src/core/workspace/api_requests.rs` 读写 API 请求定义、输出及执行快照的明文 JSON。手动保存捕获当前定义和输出，同一事务只写入发生变化的数据。启动读取定义和输出索引，打开请求时在后台按 ID 读取输出，并核对工作区修订号。导出集合时对请求定义脱敏。
- `src/core/workspace/store/history.rs` 将 API 执行历史摘要与快照在同一事务中写入。界面的追加和删除进入单一后台队列，不修改工作区修订号。日期筛选按游标分页，并使用 UTC 秒索引定位日期范围。文本搜索合并连续输入，从数据库分批读取摘要，并在进程内缓存已解析的摘要，缓存预算为 16 MiB。打开详情时按历史 ID 读取完整快照。
- `src/core/workspace/store/recovery.rs` 按对象标识合并保存快照。连续发生冲突时，以已加载版本为基准合并本实例各次待保存的对象。用户发起恢复时，工作台捕获当前快照，将排队中的修改一起交给后台与磁盘最新版本比较。`src/core/workspace/store/recovery/tree.rs` 按资源关系识别删除父级与编辑子项之间的冲突。用户的选择覆盖冲突子树，密码和请求输出跟随所属对象，同一连接下的已有查询按 ID 合并。准备跨实例恢复时，若两边新增的查询使用了同一编号，且名称或所属目录不同，保留磁盘编号，为本地新增查询分配基准、本地和磁盘均未占用的编号。同一实例连续保存时仍按原编号合并。同目录查询重名时，按用户选择处理涉及的查询。更换驱动与另一实例修改查询发生冲突时，连接配置和查询一起选择。恢复提交仍通过修订号检查，工作区数据目录变更后改为向当前目录提交。
- `src/core/workspace/store/location.rs` 在系统用户配置目录保存数据目录定位文件。更改目录时持有源库写锁，通过 SQLite Backup API 生成并校验副本，然后原子替换定位文件。其他实例在写入前验证当前目录。DevKit 管理的本地 CLI 安装目录位于系统用户配置目录。
- `src/core/preferences/mod.rs` 定义通用界面偏好。`src/ui/display.rs` 将语言、主题和字号应用到工作台，`assets/ui-en.tsv` 是界面英文词条表。
- `src/core/models/mod.rs` 定义远程模型目录、配置校验、连接测试与限时测试凭证。API Key 和模型信息一起原子写入工作空间。更换模型地址时须重新输入或清除已保存的 Key。`src/core/models/local.rs` 管理本地 CLI 授权与状态，Windows 通过 `src/core/models/local/installer.rs` 校验下载。界面位于 `src/ui/model_settings.rs`，模型管理不访问数据库连接或查询数据。
- `src/core/models/chat2db.rs` 将当前数据库结构及对话组装为生成 SQL、MongoDB Extended JSON、Redis 命令或 Elasticsearch Query DSL 的模型请求，并按模型配置校验上下文预算。`src/core/database/catalog/chat_schema.rs` 从独立浏览会话的目录响应提取表、集合和索引字段结构。MongoDB 以当前目录中的字段定义为准，缺失时复用浏览会话中按数据库保存的推断结构。缓存失效后才重新限量抽样，缓存保留字段路径和 BSON 类型等结构元数据。Redis 的数据库元数据只有查询标签的库号。Elasticsearch 从索引映射提取索引名、字段路径和类型。`src/ui/database/browser/queries/chat2db.rs` 管理各查询标签的侧栏、消息和可取消的请求。草稿的「执行」复用查询标签的会话、取消和结果区。上次选择的模型 ID 与侧栏宽度保存在工作区。
- `src/core/api/mod.rs` 定义 API 请求、输出、资源树、环境变量与历史，校验项目层级，处理资源移动、复制及脱敏。`src/core/api/request.rs` 处理地址与请求头转换、请求变更判断、保存校验、断言结果和输出更新。
- `src/core/api/transport.rs` 在独立后台线程执行 Tokio/reqwest 请求，处理取消、TLS 验证、重定向、Cookie 和批量执行进度，并根据每步执行结果生成历史记录。执行时只传递本次请求、设置和当前环境变量。每次批量执行共享一个 Tokio 运行时，依请求初始地址按需创建回环直连客户端和系统代理客户端，并在批次内复用各自的连接池。批量响应正文写入随句柄关闭自动清理的临时文件，供当前会话按需读取。历史队列空闲时，`src/ui/api/batch.rs` 最多暂留 16 MiB 原始正文供下一次归档复用。已有待处理记录时从临时文件读取。快照编码在 JSON 中直接写入 Base64 正文，并在提交事务前释放归档过程的正文引用。
- `src/core/api/assertions.rs`：JSONPath/XPath 及类型化断言，数值比较保留大数精度。一次评估按需复用已解码的正文与 JSON/XML 解析结果，工作台在断言或引用值变化后发起可取消的后台评估。
- `src/core/api/exchange.rs` 校验并导入 Talend v6、Postman v2.1、OpenAPI 3.1 和 HAR 1.2 集合。`src/core/api/exchange/formats.rs` 处理集合导出及 DevKit 扩展。`src/core/api/preview.rs` 处理 HTML 和图片预览、表单及链接。
- `src/ui/api/mod.rs` 中的 `ApiState` 将资源树、执行输出和历史分别交给 `RequestBrowser`、`RequestOutputs` 和 `HistoryState` 管理。`editor.rs` 负责编辑器和请求字段同步，`navigation.rs` 处理请求切换及未保存的编辑，`execution.rs` 管理执行、取消、进度和结果。`resources.rs` 和 `exchange.rs` 分别处理资源操作与文件交换。`views.rs` 组合 `views/` 中的请求库、请求、响应、历史和集合视图。
- `src/ui/api/save.rs` 中的 `RequestWrite` 捕获点击时的请求和输出。后台补齐延迟加载的输出后再创建副本，读取失败时恢复草稿中不会留下不完整的副本。保存成功后只更新目标请求及其输出，保留保存期间的目录移动和新编辑。
- `src/ui/api/tree.rs` 在请求库变化后更新分组、排序和搜索索引，并缓存当前筛选和折叠状态下的行顺序。请求树与批量确认列表只为 GPUI 虚拟列表的可见范围创建行。批量执行前校验一次请求库，按服务分组并按名称稳定排序。勾选状态和用户调整的顺序保存在批量计划中。文件导入、导出、上传和下载的交互回归在 `src/ui/api/tests.rs`。
- `src/ui/dialogs.rs` 提供工作台内的弹窗外壳和共用样式。业务确认、关闭查询、数据库编辑器、选择器、预览和导入导出向导通过该模块打开 GPUI 弹窗。连接表单和 API 管理窗口复用相同的遮罩、标题栏、正文间距及操作区。
- 业务确认使用紧凑宽度，表单、长文档编辑和向导根据内容分配宽度。取消使用低强调按钮，保存和提交使用主按钮，删除等危险操作使用危险样式。系统文件选择框负责打开、保存和覆盖确认，控制台与脚本执行器使用独立窗口。
- `src/core/database/mod.rs` 是数据库模块入口，按连接类型选择驱动。`src/core/database/config.rs` 定义连接配置及其保存规则。`src/core/database/query.rs` 管理查询名称与作用域校验、保存与删除、目标库配置及会话切换。工作区读写共用查询校验规则。SQL Server 和 Oracle 查询记录数据库或服务及模式，达梦查询使用模式作为目录名。命令会话和取消机制在 `src/core/database/session.rs`，结果集、行数限制和复制格式在 `src/core/database/result.rs`。
- `src/core/database/capabilities.rs` 集中定义 `DriverKind` 的查询、切库、模式、表操作和文件传输能力。界面入口和核心执行路径共用这些判断。模式目录、查询是否必须指定模式、连接时能否设置会话模式分别判断。表和视图的实际可操作性还受连接状态、对象类型、权限和未提交改动限制。
- 查询标签的“解释”在当前会话中使用驱动原生计划命令，和“运行”共用排队、取消和结果展示。`DriverKind::explain_format()` 同时决定是否提供“解释”以及如何读取结果。MySQL / MariaDB 返回原生网格和可选的 JSON，PostgreSQL / KingbaseES 与 MongoDB 返回 JSON，SQLite 与达梦返回网格。Oracle 按行读取 `DBMS_XPLAN.DISPLAY`，保留文本排版和原始网格。SQLite 校验批次只有一条语句并限制计划编译的操作。MongoDB 使用 `explain` 的 `queryPlanner` 模式。
- MongoDB 的查询补全通过独立浏览会话按当前库读取集合名称，复用查询目录缓存和过期结果检查。`src/core/database/mongodb/script.rs` 将受支持的单条调用转换为 BSON 命令，由运行和解释共用。美化脚本只重排文本空白，保留原词法内容并记录一次编辑器撤销。
- 每种驱动在 `src/core/database/` 下有独立目录。MySQL 和 MariaDB 分别保存为 `mysql` 和 `mariadb`，共用 `mysql/` 驱动和 SQL 方言。PostgreSQL 和 KingbaseES 分别保存为 `postgres` 和 `kingbase`，共用 `postgres/` 下的 tokio-postgres 驱动和 SQL 方言。`mongodb/` 使用 MongoDB 官方驱动，`redis/` 使用 redis-rs，`elasticsearch/` 通过 HTTP 访问服务。后三者共用 `nosql.rs` 和 `nosql/editing.rs` 的超时、取消、结果转换及写入状态处理。SQL Server 使用 tiberius，Oracle 使用 rust-oracle 和动态加载的 Oracle Client。两者在 `server_catalog.rs` 中使用各自的系统目录和绑定参数浏览对象。Oracle 的脚本分句、表分页与事务、表设计和文件传输分别在 `oracle/` 中实现；浏览会话按所有者绑定元数据请求，查询页用独立会话设置当前模式。Oracle 的 TCPS 信任由 Oracle Net 配置，MongoDB 使用驱动公共根证书，其余网络驱动使用系统信任库验证 TLS。
- `src/ui/database/mod.rs` 管理数据库连接状态、SQL 编辑器与结果表格。`DatabaseSidebar` 管理侧栏搜索和焦点，`DatabaseTabs` 管理页签和定位。`form.rs` 处理连接表单、测试和保存。`session.rs` 管理会话、命令执行、预览和取消。其中 `QueryAction::prepare` 根据驱动和操作选择执行选区、完整文本或生成的命令。删除连接和分组共用一条保存路径，先在工作区快照中移除配置和关联数据，提交成功后再关闭相应会话并更新选中项。异步回调按连接 ID 和会话代次定位当前连接。更换驱动保留列宽并递增会话代次，旧会话的回调失效。
- MySQL / MariaDB、PostgreSQL 和 SQLite 的查询标签在读到 64 行时可以显示一次有大小上限的预览。数据库会话继续消费原命令的结果，操作完成后按原顺序提供各语句的结果和完整行数。
- `src/core/database/password.rs` 封装内存中的已保存密码，并隐藏其调试输出。密码与连接配置在同一次工作空间保存中原子替换。
- `src/core/database/catalog.rs` 定义工作台使用的浏览请求、回复、分页和独立浏览会话。各驱动在自己的目录内执行请求。`src/core/database/catalog/transfer.rs` 定义 MySQL、PostgreSQL 和 SQLite 共用的文件格式、传输请求及导出临时文件，`src/core/database/catalog/transfer/xlsx.rs` 负责 Excel 表头和单元格读取。
- `src/ui/database/browser/mod.rs` 中的 `ConnectionBrowser` 按连接持有浏览会话、目录、页签和操作状态。断开连接时一起重置。`BrowserOperations` 跟踪对象变更、索引别名写入和例程加载。连接分别判断是否有后台任务、正在提交的写入或待处理的修改。
- `catalog_state.rs` 管理目录加载、分支复用和树与列表的选择。`catalog.rs` 发起请求，核对连接代次和节点标识，应用结果后同步选择器。`groups.rs` 管理分组，`tree.rs` 渲染对象树并处理拖拽，`objects/mod.rs` 使用同一份目录数据呈现右侧列表，处理对象打开和列宽。
- `tab_state.rs` 管理表页、设计草稿和对象编辑器的打开、移除与当前页定位，并为单个和批量关闭提供统一判断。`tabs.rs` 处理焦点、跨连接页签操作和 Elasticsearch 分页资源释放。`table_data.rs` 和 `table_view.rs` 分别负责表数据加载和显示。表页在所属连接内切换数据和结构视图。MySQL、PostgreSQL、SQLite、MongoDB 和 Redis 的专属菜单与交互测试位于各自的驱动子目录。
- `src/ui/database/browser/editing/draft.rs` 管理行草稿、删除与恢复、批量粘贴和按原主键恢复暂存。表格编辑、删除、生成 UPDATE 和核心提交校验共用 `src/core/database/catalog/edit.rs` 中的原主键检查。
- `editing/state.rs` 中的 `TableEdits` 持有每个表页的原始数据、草稿和表事务会话。空闲、启动事务、事务中、正在提交和结果待核对互斥。普通提交和事务结束共用结果处理。单条写入成功只移除对应草稿，刷新时保留其他暂存。明确拒绝时保留草稿，部分成功或结果未知时阻止再次提交，等待用户核对并清除本地暂存。以上状态逻辑不依赖 GPUI。
- `editing/mod.rs` 和 `table_transaction.rs` 负责控件交互、确认弹窗、异步回调和刷新。写入结果按连接 ID、会话代次和表页标识定位，切换页签不改变结果归属。表格加载与结构操作的忙碌状态独立于写入，关闭窗口时仍能识别正在提交的操作。
- `src/ui/database/query_drafts.rs` 中的 `QueryDrafts` 分开维护编辑中的查询和已保存版本。保存捕获点击时的文本和查询目标，提交后保留后续编辑。重命名只修改已保存版本的名称。保存并关闭时，若已有新修改，标签保持打开。
- `src/ui/database/browser/queries/mod.rs` 管理各驱动的查询标签和独立会话。服务端确认选库成功后，先更新编辑中的查询目标。用户手动保存后，稳定编号、目标和 SQL 才进入工作空间及目录。结果和会话保存在内存。`src/ui/database/browser/queries/actions.rs` 处理树、列表和标签共用的查询操作。`src/ui/database/browser/queries/view.rs` 绘制查询页，每个标签独立保存当前显示状态。
- `src/ui/database/browser/mongodb/mod.rs` 提供 MongoDB 连接、数据库和集合的菜单、索引管理、筛选及文件选择。`src/core/database/mongodb/catalog.rs` 定义浏览请求，由 MongoDB 驱动在独立浏览会话中执行，复制在临时集合中完成后按目标名发布，目标名冲突时保留已有集合。`src/core/database/mongodb/transfer.rs` 负责 JSON 和 CSV 导入导出，CSV 导出以临时 BSON 文件收集完整字段集合并重放同一次游标读取结果。
- `src/core/database/sqlite.rs` 通过内嵌 SQLite 打开已存在的文件，查询标签和浏览器分别持有连接。目录来自 `sqlite_schema` 及 SQLite 的元数据查询。`src/core/database/sqlite/editing.rs` 在同一写事务中按主键或可用的 `ROWID` 校验原始记录并提交暂存操作。`src/ui/database/browser/sqlite/mod.rs` 处理对象菜单与索引、触发器的可视化设计入口。
- `src/ui/database/browser/data_transfer/` 管理独立的 SQL 数据传输窗口。四类右键菜单传入初始范围，窗口自行加载目录并在启动前检查连接代次、表状态和重建确认。`src/core/database/data_transfer.rs` 使用独立会话，把各驱动产生的语句按长度写入自动清理的临时文件，再复查目标表是否存在，按计划单次写入或生成指定编码的 SQL 文件。原有表格文件导入、导出及 SQL 转储入口独立保留。
- `src/ui/database/browser/mysql/mod.rs` 组织 MySQL 库和对象右键菜单、单元格筛选与排序。`src/core/database/mysql/catalog.rs` 使用元数据验证字段名，并通过绑定参数读取筛选结果。`src/core/database/mysql/transfer.rs` 负责事务内导入、逐行导出及表级 SQL 转储。
- `src/ui/database/browser/table_actions/mod.rs` 为对象列表提供表菜单和应用内确认。`src/core/database/catalog/table_change.rs` 定义表操作及名称校验。MySQL 和 PostgreSQL 各自的 `table_change.rs` 在独立浏览会话中执行 SQL。PostgreSQL 在事务中复制表，MySQL 在数据复制完成后将中间表改为目标名称。
- `src/ui/database/browser/designer/mod.rs` 和 `src/ui/database/browser/designer/object_editor.rs` 为新建表和已有表编辑同一份草稿。MySQL、PostgreSQL 和 SQLite 各自的 `design.rs` 读取字段、约束、索引、触发器及表选项的快照。`src/core/database/catalog/design/` 集中管理草稿、快照模型以及预览和保存共用的 SQL 计划。已有表写入前会重新核对快照。PostgreSQL 和 SQLite 在事务中执行。MySQL/MariaDB 合并可合并的 ALTER 子句，同名外键替换和触发器变更可能需要多条 DDL，已确认的部分成功会重新读取快照并保留剩余草稿。
- `src/ui/database/browser/script_window.rs` 和 `src/ui/database/browser/console.rs` 管理文件执行和交互命令的独立窗口。它们绑定发起操作的连接代次和数据库，各自持有会话。文件选择与开始执行分开，批次不会自动重试。
- `src/ui/database/browser/maintenance.rs` 根据驱动和对象生成维护菜单，在目标库的独立会话中执行已确认的命令。
- `src/ui/database/browser/designer/new_table.rs` 管理连接下的新表设计页签。表名、模式与各项设计在保存前保存在内存中，由独立浏览会话执行建表及关联的对象定义。
- `src/ui/database/browser/objects/editor.rs` 管理视图与 MongoDB 函数的编辑页签，首次显式保存时命名。`src/core/database/catalog/view_editor.rs` 为 SQL 预览、数据预览和保存生成各驱动的 SQL。MongoDB 视图通过独立浏览会话读取源定义并执行聚合预览。
- `src/core/database/catalog/edit.rs` 定义行编辑能力、主键元数据、改动校验和提交结果。各驱动的 `edit.rs` 根据这些信息执行原行冲突检查和写入。
- `src/ui/database/browser/editing/mod.rs` 管理表标签暂存、单元格编辑、提交和退出保护。新增、编辑和确认删除共用单条提交链路，成功后重新读取当前页并按原记录标识恢复其他暂存，保留原来的并发校验依据。显式表事务中的改动通过事务提交。
- `src/core/engine.rs`：Rust 实现的编码、JWT 解析和工具执行分发。
- `src/core/native/` 实现 JSON 格式化、配置转换和文本比较。文本比较将差异行直接移入结果的 `details.rows`，避免再次序列化。JSON 格式化在解析后的值树上一次完成 IEEE-754 数值转换和数字键排序，再直接生成两空格缩进的输出。
- `src/core/documents.rs`：Rust Mermaid → SVG，resvg 图片栅格化、svg2pdf 矢量 PDF、pulldown-cmark / ironpress Markdown PDF；无需外部浏览器渲染进程。字体使用本机字体库，支持中文。
- `assets/`：12 个内置 Mermaid 模板、工具示例和应用图标；没有可执行脚本。
- `build.rs` / `assets/devkit.rc`：将 `assets/devkit.ico` 编译到 Windows EXE 的资源 1，供资源管理器和 GPUI 窗口使用；Debug、Release 均包含图标。
- `vendor/accesskit_windows/`：固定版本的 Windows 无障碍适配器补丁，将已销毁窗口的坐标查询转换为 UI Automation 的元素失效错误，保留上游许可证和原生回归。
- `vendor/gpui-pre-windows/`：固定版本的 Windows 平台生命周期补丁，在窗口销毁前释放原生资源，并避免重复销毁及退出后焦点回调。

工具计算使用 serde_json、serde_yaml_ng、toml、roxmltree 和 similar 等 Rust 库。

数据库的连接配置按驱动使用带类型标签的数据，各驱动实现自己的会话、命令执行与取消操作。连接列表和任务回调复用通用生命周期，编辑器语言与连接字段由驱动决定。达梦 DM8 使用内置异步驱动，每个 SQL 标签使用独立会话，取消或超时会关闭该会话。服务器拒绝执行时保留错误码。达梦将模式作为对象目录和查询会话的定位键，目录查询和 Chat2DB 都按模式限定元数据。表编辑用主键加锁并核对原始行，整表导出逐批写入临时文件。驱动的单次执行和 TLS 握手约束见[补丁说明](../vendor/dm-rust/README.md)。Redis 保存单机、集群或哨兵拓扑。集群客户端按槽路由，浏览按主节点维护扫描游标，Lua 编辑使用与目标键同槽的临时键。哨兵在建连时发现主节点。MongoDB 单独保存认证库，Elasticsearch 不保存数据库名。MongoDB、Redis 和 Elasticsearch 在取消或网络故障后丢弃整个后台运行时/连接，服务端明确拒绝的命令允许修正后继续执行；不自动重放写入。

MongoDB 使用一个后台执行线程的 Tokio 运行时，让驱动监控在命令线程空闲时继续处理心跳和连接池事件；不能随命令等待暂停运行时，否则流式监控会在空闲后超时。Redis 和 Elasticsearch 保持各自的当前线程运行时。

NoSQL 数据编辑复用公共暂存/提交生命周期，使用完整文档或键值行模型，隐藏并发令牌并标记不可修改的标识列。MongoDB 保存 canonical Extended JSON 并以 findAndModify 原子校验原文档；ES 使用 `_seq_no` / `_primary_term` 条件写入；Redis 使用 DUMP 指纹与 Lua 临时键构造/替换，保留 TTL 和 stream 消费者组状态。每个记录独立提交；统一结果区分全部成功、未写入、部分成功和结果未知。部分成功及未知结果在 UI 中锁住再次提交，核对并清除暂存后才能刷新，不能按 SQL 整批回滚语义处理。

`src/ui/database/browser/redis/mod.rs` 将键菜单接到现有暂存网格，并将键名和类型筛选作为 SCAN 参数传给当前逻辑库。浏览连接复用当前条件下各节点的游标和已经读到的键，缓存受时间和空间限制。刷新、切库、改变筛选以及提交后重新扫描。单机与哨兵每次批量读取最多 16 个键的完整快照，集群并发执行逐键快照并按槽路由。Redis 查询草稿由独立命令会话连接对应的逻辑库。

`src/ui/database/browser/postgres/mod.rs` 提供模式目录和数据库、模式的右键操作。数据库 DDL 使用配置的默认库作为维护会话，模式 DDL 连接目标库。只读视图浏览和函数定义沿用独立浏览会话。模式查询使用单独的 SQL 会话，保存目标模式并在连接时设置搜索路径。

PostgreSQL 表文件传输由 `src/ui/database/browser/transfer/mod.rs` 处理格式选择、系统文件窗口和导入确认，`src/core/database/postgres/transfer/mod.rs` 使用独立浏览会话分块执行客户端 COPY。导入在事务内按文件列名匹配目标字段，导出在完整读取后原子替换文件。服务端类型和约束错误保留 SQLSTATE，界面提示省略原始载荷。`src/core/database/postgres/transfer/xlsx.rs` 按单元格读取第一张工作表并复用 COPY 导入，导出逐行写入工作簿。

工具回归覆盖编码、格式化、文本比较、Mermaid 渲染与文档导出。运行方式见[开发指南](DEVELOPMENT.md#验证)。
