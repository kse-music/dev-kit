# dm-rust 0.1.1

本目录含 DevKit 构建使用的上游库源码和 Apache-2.0 许可证。上游提交为 `ed3cc69d9cbe8af3605c203b549baf5fe4fa7629`。[上游版本](https://crates.io/crates/dm-rust/0.1.1)

DevKit 的 SQL 执行入口 `Connection::query_multi` 将每个批次只发送一次，遇到计划失效错误也直接交还调用方。`ConnectOptions::require_tls` 允许调用方在发送登录信息前拒绝明文握手。协议日志只保留命令号、长度和计数。

执行计划通过直接执行模式读取服务器返回的计划文本。整表导出使用单个游标，分批读取并写入文件。升级时复核这些行为。上游提供等价行为后可移除本地补丁。
