# D13 · NovelAI 参考设置离线预检

只验证**明确用于本次操作的参考设置组合**，不读取图片、路径、凭据或工作室状态。本地查看、拖进参考栏、使用同版本画师串，都不能自行视为选用参考图或批准上传。预检通过既不创建任务，也不表示已具备可用的生图接口。

## 本地调用

```sh
# 仅用类型名，不给路径或图片。前两项应成功，后两项应返回非零退出码。
cargo run --offline --locked -p huige-core --example novelai_reference -- 4.5 inpaint character style
cargo run --offline --locked -p huige-core --example novelai_reference -- 5 text character both outfit
cargo run --offline --locked -p huige-core --example novelai_reference -- 5 inpaint character
cargo run --offline --locked -p huige-core --example novelai_reference -- 4.5 text style vibe
cargo test --offline --locked -p huige-core --test novelai_reference
```

- `huige_core::novelai_reference::controls` 给出切换版本或类型后的选项。复用 `artist_presets::Version` 的版本标识，不从画师串、旧 PNG 或写词配置推断模型。
- `inspect` 只检查当前启用的精确参考设置和 Vibe 数。错误指出第几张精确参考图（从 1 开始）。不兼容的旧选项即使显式为 `false` 也报错，由用户决定是否移除；不静默丢弃。没有选用任何参考时，普通文生图应走原路，不应假造参考输入。
- `inspect_registered` 额外用 [D16 的注册表](D16.md) 校验目标。只对将下述完整官方展示名作为**本地公开 ID** 的受信任适配器生效；它们不是 API 路由字符串。仅匹配 `CloudApi`，须同时具备目标操作和 `MultiReference`。现有能力表没有单图参考声明，因此对单图也保守要求该能力。此处不自动注册任何适配器、切换后端、推导 API 载荷、报价或授予执行权限。
- 对文生图以外的组合，仅处理有明确依据的 V4.5 精确参考局部重绘。图生图与参考、Vibe 与局部重绘等其余组合在此预检中标为未核验，不等于宣布服务商永远不支持。保真度按当前编辑器策略接受有限值 0–1，未校验 Strength、Vibe 编码参数和图片内容。不将 `Advice` 用作完整参数快照或发图许可。

## 官方依据

2026-12-16 核对 NovelAI 产品文档，非真实供应商联调：

- [Image Generation Models](https://docs.novelai.net/en/image/models/)：NovelAI Diffusion V4.5 Full、NovelAI Diffusion V4.5 Curated、NovelAI Diffusion V5 Full、NovelAI Diffusion V5 Curated。
- [Precise Reference](https://docs.novelai.net/en/image/precisereference/)：V4.5 提供保真度，可搭配局部重绘；V5 增加服装参考，角色类参考可选择保持服装（单角色默认关，角色兼风格默认开）。多张角色参考会混合特征，不能按不同人一一绑定；预检返回提醒，不去重。精确参考与 Vibe 互斥。
- [Vibe Transfer](https://docs.novelai.net/en/image/vibetransfer/)：一次最多 16 个 Vibe。这一上限不套用到精确参考；两种方式均可能有额外费用，勿把未报价视为免费。

此切片未改提示词解析、画师串、GUI、CLI 工具、任务队列或数据库。未运行 Windows 或真实 API；没有向任何服务发送参考图。
