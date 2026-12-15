# ADR 0003 · 本地工作室状态与事件订阅

本轮接入单一数据目录中的工作室。Linux 本地测试，Windows 实机待验收。

## 决策

复用 Rust Core 的 Storyboard、DialogueBook 和 LocalStore。保留 projects/storyboard.sqlite 的 storyboard 表，新增 studio 和 events。原草稿从版本 0 开始。避免同时运行旧版写入程序，旧版不产生事件。数据库打开失败时启动报错，避免以空白快照覆盖原稿。

用 SQLite IMMEDIATE 事务串行写入。GUI、CLI 和已批准的助手修改校验工作室版本。旧 Storyboard::save 兼容入口比较预期内容。业务数据、事件与逆操作一起提交。无变化、冲突及回滚不会新增事件。事件 version 是全局去重键，origin 标记 gui、cli 或 agent。change.edit 包含目标和变更，整板操作用 change.board 携带新分镜板。撤销跳过选择变更，按后进先出应用最近未撤销的逆操作，生成更高版本并记录 undo_of。指定事件的 `undo_revision` 只有在目标仍为最新可撤销事件时才成功，防止调用方用新快照误撤销后来一条人工编辑。已有助手的单次还原仍校验原提案和目标，作为一次普通修改入库。

GPUI 每 250 毫秒检查事件版本，变化时在一个读事务内取最新快照，可合并多次刷新。用户输入直接写入，静默设置的提示词和选择也会定期检查。选择为最近一次保存的上下文，退出后仍可读。CLI 按游标每批读取至多 128 条事件，空闲时每 250 毫秒检查。无需后台服务或网络。详见 [命令和权限](../agent/tools.md)。

## 取舍与复现

全局版本可能使不同字段的同时编辑冲突。逐次输入与整板历史会占用磁盘，当前无自动清理。事件包含本地创作文本，备份和分享数据库前需注意隐私。模型参数、焦点和未保存草稿不在同步范围。

运行 `cargo test --workspace`。在独立数据目录启动 GUI，另一进程运行 `agent watch 0`，检查 GUI 的选择事件。按工具文档修改正负提示词与示例对白，检查窗口刷新。新建幕、保存备注并选中，再用 read_selected_panel 核对。用旧版本尝试撤销应失败，最新版本撤销后应看到新事件和旧内容。Windows 需在确认提交后对相同 SHA 运行 Windows EXE，使用 `gh run download <run-id> -R haotemans/huige -n huige-windows-portable-x64 -D huige-sync-<run-id>` 取包复验。
