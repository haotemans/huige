# B07 · PNG 参数来源检查

从图库选择原图后，本地宿主可调用 `NovelAiImageParameters::inspect_png(&item.original)`，一次返回不含原文的 `provenance` 和可选参数 `settings`。仅在用户明确要求套用或查看参数时使用后者。不要将文件路径或完整参数传给未获授权的工具和模型。图库缩略图不是原图。

```powershell
.\huige-cli.exe gallery provenance .\saved.png
```

例如，图片有可读的 NovelAI 声明但缺少 Seed，返回：

```json
{"status":"novel_ai","can_apply":false,"missing":["seed"],"unsupported":[],"dimensions_match":true}
```

- `provenance` 只输出状态、布尔值及规范字段名，不输出文件路径、提示词、Seed 值、模型名、其他元数据或原始错误。宿主传入的路径仍可能出现在终端历史中。本入口是有文件读取权限的本地 CLI，不是 Agent 的路径读取工具。
- 保留 `gallery settings` 的显式完整参数查询及 GPUI 的 `read_png`：正向、负向、Seed、CFG、步数、采样器、宽、高八项完整且受支持才返回原参数，否则 CLI 为 `null`。缺失和 JSON 的 `null` 均视为缺失；明确的零 Seed、空负向仍有效。不用当前编辑器默认值补齐旧图。
- `dimensions_match` 比较 PNG 图像头和生成参数尺寸；任一生成尺寸缺失为 `null`。二者不一致时如实报告，并沿用旧逻辑提供参数中声明的尺寸，不推断它为何变化。
- 仅按文件内 `Software` 和 `Comment` 识别，不能认证来源、模型或模型版本。即使 `can_apply` 为真也不保证复现。未读隐藏水印，不重建完整请求，不启动生成或更改原件。

其他状态：不可读 `unavailable`、超限 `read_limit`、容器无效 `invalid_png`、无声明 `missing_software`、软件不支持 `unsupported_software`、同名块歧义 `ambiguous_text`、缺注释 `missing_comment`、元数据格式无效或解压失败 `invalid_metadata`。这是只读检查，以上均返回 JSON；参数错误（如缺路径）才按 CLI 用法报错。

两个读取入口共用限制：文件最多 128 MiB、65,536 块、非图像块数据合计最多 8 MiB、Software 最多 256 字节、Comment 最多 512 KiB。压缩文本解压时限制输出，解压超限也归为解压失败。按块检查到 IEND，拒绝损坏的 CRC、重复的 Software/Comment、非对象注释或重复的已知字段。跳过像素解码，不能视为图像完整性检测。超限或格式不符只禁用套用，不改图库预览策略。

复验：`cargo test --locked -p huige-core -p huige-cli --test png_provenance`。使用合成 PNG 和真实 CLI 子进程，不访问私人作品或供应商。Windows 窗口和 NSH 的来源提示尚未验收。
