# A02 · 正负提示词同步

沿用 [ADR 0003](../adr/0003-studio-sync.md) 的单工作室、全局版本和事件表。不增加第二份状态，不启动服务器。受信任的宿主确认当前目标与授权后，可直接调用 `huige_core::sync::Store`。这些方法不访问 API，不发起生图，不把 CLI 的 `--approve` 当身份认证。

## 读写契约

- `prompt_snapshot()` 在同一读事务内返回 `version`、`positive`、`negative`、`undoVersion`。只有最近可撤销的修改是提示词时，最后一项才有值。
- `patch_prompt(PromptPatch, Origin)` 接受例如 `{"expectedVersion":"7","positive":"水彩，雨后"}`。省略负面词表示保留，显式 `""` 表示清空，`null`、空补丁和越权字段均拒绝。来源由宿主传入，不能由模型或 JSON 指定。版本在 Rust 内为 i64，新桥接协议使用非负十进制字符串，旧 CLI 的整数 JSON 不变。
- 写入锁内检查预期版本、补全未修改字段、复用既有校验、记录逆操作及事件。成功后 `snapshot.changed_since(expected_version)` 为 false 表示内容无变化、无事件；旧版本报 `WouldBlock`。收到冲突或 I/O 错误时留住本地草稿，重新读取供用户比较，**不要自动换新版本重试**。若正编辑或拼音组词，先缓存远端快照，不抢焦点。
- `undo_prompt(expected_version, target_version, Origin)` 只撤销指定且仍在栈顶的提示词事件，不会把一次漫画修改当作提示词撤销。无关选择变更仍须先刷新预期版本。若原事件与逆操作在提示词类型上不一致、版本错位、目标是撤销事件，或当前正负词已偏离栈顶实际写入内容，则拒绝操作并保留原件。
- `prompt_changes(after)` 每次扫描最多 128 条全局事件，只投影正负提示词。按 `nextVersion` 继续，直到 `hasMore=false`；即使 `events` 为空也要推进。返回的 `snapshot` 是当前读事务的最新状态，不要再把较早页内容重放到编辑器。版本断档或游标领先时 `reset=true`，只清历史缓存并重新对齐快照，不清草稿。事件键与载荷版本矛盾时返回错误，不发布进度，不回退到默认文本。
- 全局版本仅能去重已提交事件，**不是**可跨重启重放的操作回执。不同工作室不得共用游标；没有项目级隔离、模型参数、未提交草稿或输入法状态同步。未验证真实桌面渲染和 Windows 运行。

## 复验

```sh
cargo test --locked -p huige-core --test prompt_sync
cargo test --locked -p huige-cli --test prompt_sync_process
cargo run --locked -p huige-core --example prompt_page
cargo run --locked -p huige-core --example prompt_page -- --full
```

CLI 测试只复制当前构建的可执行文件到独立临时目录，核实 `portable.flag` 生效后，以真实子进程和宿主 Core 互读、制造冲突及撤销。它不是 GUI 验收。性能样例临时写入 128 次八格分镜整板替换，约 43 MB；分别读取提示词页与完整事件页。输出单次读取耗时，Linux 另报单进程峰值常驻内存（含造数），不可据此外推桌面内存或吞吐量。
