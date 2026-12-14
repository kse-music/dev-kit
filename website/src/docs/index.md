# 安装与快速上手

[打开 GitHub Releases](https://github.com/kse-music/dev-kit/releases)，展开目标版本下的 **Assets**，按操作系统和处理器架构选择文件。每次发布的附件可能不同。

| 系统 | 选择安装包 |
| --- | --- |
| Windows x64 | 下载 `-setup.exe` 运行安装程序。便携版请解压 ZIP，再启动 `devkit.exe`。 |
| macOS | 选择 Apple Silicon 或 Intel 版本，打开 DMG，把 DevKit 拖到“应用程序”。也可下载应用 ZIP。应用使用临时签名，未经 Apple 公证。 |
| Linux x64 | 按发行版选择 DEB、AppImage 或 `tar.gz`。运行需要桌面环境和 Vulkan 驱动，构建基线为 Ubuntu 24.04。 |

Windows x64 是默认构建目标，macOS 和 Linux 按版本提供。需要自行编译时，请参阅[源码构建说明](https://github.com/kse-music/dev-kit/blob/main/README.zh-CN.md#从源码运行)。

## 第一次启动

打开 DevKit，左侧活动栏依次是工具、数据库和 API，底部齿轮用于设置界面语言、主题和快捷键。

1. 打开 **JSON 格式化**，把下面的内容粘贴到左栏。右栏会自动显示缩进后的结果。
2. 把 `true` 改成 `false`，查看结果如何变化。按 `Ctrl+Enter` 可以立即执行。
3. 切换到其他工作区，再回到工具，刚才的标签和输入还在。

```json
{"tool":"DevKit","options":{"preview":true}}
```

## 继续探索

- [工具箱](./tools.md)介绍文本比较、配置转换、Markdown 预览和 Mermaid 导出。
- [数据库](./database.md)介绍如何创建连接、选择数据库和查看对象。只想在本机尝试时，可以使用独立的 SQLite 示例文件。
- [API 调试](./api.md)介绍如何建立请求库。[请求与响应](./requests.md)讲解参数、断言和集合导入。
- 在保存密码、JWT 或 API 请求之前，请先了解[工作区的明文存储与联网行为](./storage.md)。

## 更新

Windows x64 安装版可在 **设置 → 关于** 检查更新。便携版和其他平台请到[版本发布页](https://github.com/kse-music/dev-kit/releases)下载对应文件。v0.8.1 及更早版本仍使用旧更新地址，升级到 v0.9.0 或更高版本时需要从此发布页手动下载一次。
