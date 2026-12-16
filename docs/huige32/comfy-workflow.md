# D15 · ComfyUI 工作流映射（离线预检）

**当前入口是 Rust API，不是生图按钮。** 只预览单张文生图的 API 格式工作流，不连接 ComfyUI、不排队、不执行节点、不保存原工作流或模型凭据。格式参照官方 [API 示例](https://github.com/Comfy-Org/ComfyUI/blob/master/script_examples/basic_api_example.py) 和 [内置节点定义](https://github.com/Comfy-Org/ComfyUI/blob/master/nodes.py)。

1. 在 ComfyUI 使用 **File → Export (API)**。传入解码后的节点对象，不是编辑器 UI JSON，也不加外层 `prompt`。文件大小限制、拒绝重复 JSON 键与原件不可变由导入宿主负责；本接口只接收 `serde_json::Value`。
2. 用 `Mapping::bind(&graph, None)` 从输出反查连线；多输出返回 `ChooseOutput(ids)`，宿主展示后用 `Some("9")` 一类明确的输出 ID 重新绑定。不得按编号或标题猜正负词。缺少节点会返回具体数字 ID，端口不符会指出输入名。
3. 宿主可在项目内保存 `mapping.record()` 的版本化 JSON，再用 `Mapping::restore(&current, &record)` 恢复。记录只含所选支路节点 ID、输出种类、LoRA 链顺序和格式版本。若换线、增删 LoRA、调换正负词、变更节点类型或记录版本异常，须重新确认。**结构映射不等于授权**，模型文件、提示词、参数或工作流内容变化后仍要依据最新会话快照重新核对生成权限、费用与模型能力。
4. `mapping.preview(&current, Edits { positive: Some("雪山"), seed: Some(42), ..Default::default() })` 返回新节点对象。二次校验后只保留选中的输出及其依赖，不带编辑器元数据、无关节点或其他输出。没有填写的项沿用当前值，`Some("")` 可单独清空提示词。原图不变；预览仍可能包含用户输入和模型文件名，不能写进普通日志、当作可直接提交的请求或上传。

支持的支路：`CheckpointLoaderSimple` → 可选同源 `LoraLoader` 链（最多 16 个）→ 两个独立的 `CLIPTextEncode`；`EmptyLatentImage` → `KSampler` → `VAEDecode` → `PreviewImage` 或 `SaveImage`。只接收 1–20 位数字字符串 ID，最多 256 节点，每段提示词最多 65,536 字节，批量为 1。宽高为 16–16,384 范围内的 8 倍数；种子是 Rust u64，跨 TS 边界请使用十进制字符串而非不精确的 JS 数字。

暂不支持任意自定义节点、子图编号、独立 CLIP/VAE 加载器、动态链接参数、手选任意输入端口。不能据此声称某个本地模型（含 Anima、Illustrious）、采样器或 LoRA 已安装兼容。真实模型校验、执行、输出路径策略、GUI、Windows 和断线恢复尚未联调。

复测：`cargo test --offline --locked -p huige-provider`；仅本模块集成场景：`cargo test --offline --locked -p huige-provider --test comfy_workflow`。使用合成 JSON，无真实工作流或付费请求。
