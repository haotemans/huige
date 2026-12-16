# H30 · 对话连接与临时密钥

范围：仅 `huige-provider` 的 OpenAI 兼容文本接口。**配置不是授权**。此处不提供生图路由、上传权限、预算或任务审批。仅设置连接不会联网，也不会创建数据库记录。

## 宿主接入

1. 用户确认对话服务与模型后，用 `ChatRoute::new(base, model)?` 检查目标。要求 HTTPS，支持 Base URL 和完整 `/chat/completions` 地址；拒绝含用户名、密码、查询、片段、控制符、歧义斜杠或过长的地址。模型 ID 非空，最多 160 字节，不含控制符。
2. 用 `route.bind(key)?` 获取不可序列化的临时 `ChatCompletions`。它只借用密钥，使用标为敏感的 Bearer 头，不跟随重定向。不要把凭据放进模型 ID、URL 路径、提示词、工具参数、SQLite、事件、配置文件或任务快照。
3. 发送前核对 `chat.bound_to(&current_route)`、凭据修订号与本次授权；每次更换地址、模型或密钥都应丢弃旧绑定、清空旧上下文并提升宿主修订号，切回原值也一样。绑定后用其他模型调用 `complete`、`turn` 会在建立连接前失败。路由相同不等于密钥、创作对象、输入或授权仍有效。
4. 只将 `diagnostics()` 提供给诊断工具：传输协议、接口类型、是否固定模型。不要打印原始请求/响应。路由与连接对象的 Debug 不输出地址、模型或密钥；拒绝原因不回显用户输入。
5. A01 仍维护唯一 Store；D16 负责生图路由与报价；G26 负责意图与一次性执行；A04 负责排队、预留与结算。这些检查不能由文本配置取代。

兼容入口 `ChatCompletions::new(base, key)` 仍允许逐请求选择对话模型，**不代表已固定模型**。它与新入口共用 URL、模型、密钥和消息检查。请求 JSON 与返回给 Agent 的消息若含当前密钥的明文字面量则拒绝；少于 8 字节时仅比较完整字段。此防误贴措施不识别编码、拆分、变形或其他密钥，不替代宿主在写日志之前的检查。旧 GPUI 仍可能先记录用户手打的聊天内容，切勿把密钥贴进消息。

## 复验与限制

```sh
cargo fmt -p huige-provider -- --check
cargo test --offline --locked -p huige-provider -p huige-agent
cargo clippy --offline --locked -p huige-provider --all-targets -- -D warnings
```

基线 PR #12 `b2e13bb` 隔离 Linux：原有 Provider 单测 2 个；此切片 Provider 单测 6 个、公开 API 文档测试 1 个、禁止序列化编译反例 2 个、Agent 单测 12 个通过。公开 API 测试使用本机回环监听器断言拒绝请求产生零连接；旧 HTTP 传输测试也仅使用合成回环响应。无真实供应商、密钥或图片。

未实现系统凭据库、存储加密、内存清零或独立的宿主权限 UI。旧 Agent 封装仍用兼容入口；新 NSH 宿主须接入固定路由和撤权检查。未核验真实服务、Windows 运行、NSH 界面或打包。
