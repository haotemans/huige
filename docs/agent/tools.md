# Agent Tools：本地工具边界

绘格默认提供三个类型化工具，统一经 Rust Core 分派。工具本身不授予 Shell、出图或直接写入权限。

| 工具 | 行为 |
| --- | --- |
| `lookup_tag` | 支持 `artist`、`character`、`general`，通过内置词库和可选 SQLite 索引按中文、原名或别名搜索，最多 12 条。不查询网络。 |
| `read_selected_panel` | 读取宿主选中的漫画分镜、对白与版本。模型不传分镜 ID，也不能改变选择。顶栏 Agent 的「读取对白」使用这个入口。独立 CLI 从一致快照读取最近保存的选择。示例保留 `status: panel`、`panel`、对白 `text` 和格 `revision`；自建分镜明确返回 `status: story_panel`、`scene`、`panel`、备注 `note` 和工作室 `version`，不把备注当对白。未选中时报错。 |
| `submit_prompt_draft` | 返回待用户确认的草稿；不修改画布、模型设置或提示词，不出图。正向必填，`negative` 省略时保留原负面；显式空串代表确认时可清空。 |

本地「写提示词」预览使用同一草稿校验。点击「应用」之前不会改变生成面板，模型要一致，草稿与当前提示词也必须与预览时一致，否则要求重新预览。应用不会发送出图任务。

CLI 是给开发者与本地 Agent 使用的工具入口，你日常仍使用 GUI。Windows 便携包可运行同目录的 `huige-cli.exe`；以下旧命令仍兼容。独立 CLI 不链接 GPUI，不启动窗口。

```powershell
.\huige.exe agent tools
.\huige.exe agent tool-call '{"name":"lookup_tag","arguments":{"category":"character","query":"初音未来"}}'
.\huige.exe agent tool-call '{"name":"submit_prompt_draft","arguments":{"model":"anima","positive":"masterpiece, a rainy street"}}'
```

第二条依赖已安装的离线词库。第三条只输出 `needs_user_approval`，不会在另一个窗口中创建草稿或改变状态。对话栏根据当前工作区单独提供受限工具，见[创作助手](scene-planner.md)。模型不能调用 CLI 的批准写入接口。

## 只读提示词工具（宿主按需选择）

需要协助写词时，宿主可以只提供以下两个工具，**不要把完整 CLI、整库快照或执行命令的权限交给模型**。原 `agent tools` 和 `agent tool-call <JSON>` 的默认三项不变；不合并两个注册表。此模式不打开网络、不写数据库、不登记或批准提案、不入队。它不是身份认证、远程 MCP 或沙箱。

- `read_current_prompt`：只返回已保存的正面词、负面词、工作室版本和结果类型。不返回分镜、历史、路径或撤销目标。读取当前单工作室，**不包括**未保存输入、模型标识、其他项目或会话。宿主必须先核对数据目录、目标及读取许可；允许本地读取不代表允许发送给云端。
- `preview_prompt_draft`：按原样带回上一次读取的十进制字符串 `version`，用作 `expectedVersion`。旧版本拒绝，即使变动来自分镜。重新读取后需重新核对差异，不得自动换新版本重放。复用既有草稿校验：正向去除首尾空白后非空，每个字段最多 16 KiB UTF-8；负向省略表示保留、空串表示建议清空、`null` 无效。`model` 是草稿目标，不证明用户已选该模型。成功返回 `status: preview` 及校验后的草稿，并非编辑器写入回执。随后宿主如有写入权限，仍须重新核对目标、模型、权限与版本，走[同步接口](prompt-sync.md)。

独立 CLI 只从标准输入读取一条 UTF-8 JSON（最多 256 KiB），按 EOF 结束。以下为 PowerShell 7.3+ 示例，实际集成可直接用 Rust 的 `agent_tools::prompt::{registry, decode, dispatch}`，将宿主授权的最新 `PromptSnapshot` 传给 `dispatch`。不要记录请求、原始提示词或工具返回正文。

```powershell
.\huige-cli.exe agent tools --prompt-only
$s = '{"name":"read_current_prompt","arguments":{}}' | .\huige-cli.exe agent tool-call - --prompt-only | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw "请先在绘格保存提示词" }
@{name="preview_prompt_draft";arguments=@{expectedVersion=$s.version;model="anima";positive="rainy street"}} | ConvertTo-Json -Compress | .\huige-cli.exe agent tool-call - --prompt-only
```

`Store::local_prompt_snapshot()` 使用只读 SQLite 连接，在同一读事务中验证当前结构并读取状态。不创建目录或数据库、不做旧库升级；文件缺失、版本不适配、编辑状态未保存时均报错。先在可信绘格宿主中正常打开、升级和保存。复测：`cargo test --locked -p huige-core --lib agent_tools::prompt` 和 `cargo test --locked -p huige-cli --test prompt_tools`（隔离便携目录、真实 CLI 进程，并非 Windows GUI 实测）。

## 跨进程读写

以下是独立于模型工具注册表的宿主命令。GUI 与 CLI 的 `--data-dir` 必须一致。先读快照，再从返回的 version 订阅。以下示例使用 PowerShell 7.3+。

```powershell
$s = .\huige.exe agent snapshot | ConvertFrom-Json
.\huige.exe agent events $s.version
.\huige.exe agent watch $s.version
```

两个读取命令按版本升序输出 JSON Lines。events 读到当前末尾后退出，watch 持续等待。重连时传最后处理成功的版本。版本有缺口或更换数据目录时重新取快照。

用户批准后，宿主才可执行以下写入。每条命令返回新快照，冲突时退出失败，应重新读取并确认。不要用 read_selected_panel 的 revision 代替工作室 version。

```powershell
$s = .\huige.exe agent snapshot | ConvertFrom-Json
$s = .\huige.exe agent apply $s.version '{"op":"prompt","positive":"purple lotus","negative":"fog"}' --approve | ConvertFrom-Json
.\huige.exe agent apply $s.version (ConvertTo-Json -Compress @{op="undo_revision";version=$s.version}) --approve
```

幕和格都从 1 开始。其他命令如下。

| JSON | 作用 |
| --- | --- |
| `{"op":"undo_revision","version":7}` | 只撤销指定的第 7 版事件；目标不是最新可撤销记录则拒绝，不碰之后的手动修改。外层版本仍须是最新快照；单纯切换选中格不会挡住指定撤销。 |
| `{"op":"undo"}` | 兼容原命令，总是撤销当前最新一条可撤销记录，不适合撤销指定的 Agent 修改。 |
| `{"op":"add_scene"}` | 新增一幕及首格 |
| `{"op":"add_panel","scene":1}` | 在第一幕追加一格 |
| `{"op":"note","scene":1,"panel":1,"text":"夜景"}` | 保存自建分镜备注 |
| `{"op":"dialogue","panel":2,"text":"到了"}` | 修改示例第二格 |
| `{"op":"select","selected":{"scene":1,"panel":1}}` | 选择自建分镜。省略 scene 选择示例，selected 为 null 清除共享选择 |

`--approve` 表示受信任宿主声明已获批准，无法验证操作者身份。不要向模型开放任意命令行。云团仍默认只读。详见 [ADR 0003](../adr/0003-studio-sync.md)。

## 漫画备注的持久化审批

这是一条供 CLI 和未来 UI 接入的 Rust Core 路径，当前 GPUI 对话栏尚未换用它。
以下命令不是模型可直接调用的工具。例子假定第二幕第一格已存在：

```powershell
$s = .\huige.exe agent snapshot | ConvertFrom-Json
$p = .\huige.exe agent comic-note stage $s.version 2 1 '新备注' | ConvertFrom-Json
.\huige.exe agent comic-note pending
# 用户明确确认之后才执行：
$r = .\huige.exe agent comic-note approve $s.version $p.id --approve | ConvertFrom-Json
.\huige.exe agent comic-note receipt $p.id
# 撤销前重新读取工作室当前版本：
$s = .\huige.exe agent snapshot | ConvertFrom-Json
.\huige.exe agent comic-note undo $s.version $r.id --approve
```

用 `comic-note discard <ID> --approve` 丢弃；只清指定的未确认提案。读取 `pending` 或
`receipt` 不写画布、不请求模型。同一次确认的重试返回原来的 `applied_version`，不是当前版本。
若原幕已修改，拒绝确认并保留预览。若随后保存了另一项可撤销改动，拒绝误撤后来的改动。
