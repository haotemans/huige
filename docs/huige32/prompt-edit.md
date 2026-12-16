# E17 · 精确修改选中的提示词

`huige_core::prompt_edit` 是 [A02 提示词写入](../agent/prompt-sync.md) 前的无副作用预览。它不访问数据库、模型或生成队列。没有新增持久化格式，不改变 GPUI 的旧操作路径。

## 宿主用法

从同一工作室读取最新 `PromptSnapshot`。按当前字段的原文取得有序半开区间，单位是 **UTF-16 码元**。例如正向提示词为 `🎨蓝色卫衣，格子裙`，仅将衣服改为白衫：

```rust
use huige_core::prompt_edit::{Field, Replacement, Selection};
use huige_core::sync::Origin;

let current = store.prompt_snapshot()?;
let selection = Selection {
    version: current.version,
    field: Field::Positive,
    range: 2..6,
    expected: "蓝色卫衣",
    locks: &[0..2, 7..10],
};
let preview = selection.preview(&current, Replacement::Text("白衫"))?;
assert_eq!(preview.after, 2..4);
assert_eq!(preview.locks, [0..2, 5..8]);
// 仅在用户选择、目标工作室与权限仍有效且输入法未在组词时写入。
let saved = store.patch_prompt(preview.patch, Origin::Gui)?;
```

- 版本或原文不符返回 `WouldBlock`。保存时仍在 Core 的同一事务中检查版本、校验长度与字符、发布事件并登记撤销。冲突后保留本地输入，重新选取，不自动替换版本号。
- `before` 和 `after` 为原文和预览的替换区间，供比较和局部高亮。只写选定字段；删除整个选区用 `Text("")`，不会清空另一字段。未改内容保留原始字节，包括换行、中文标点、空格、未知词和混合描述。
- 锁词为本次编辑、同一字段同一版本的保护范围；不能覆盖、删除或在内部插入。只有保存成功后才采用新范围。外部整段编辑、切换作用域或撤销后需重新校准；此接口不是全局权限，也未建立跨重启锁词表。
- 依赖已有锁定版本的 `unicode-segmentation`（1.14.0，MIT OR Apache-2.0）。拒绝截断代理对、组合附标、连接符表情及 CRLF，也拒绝在边界拼接成与选区外共享的字素。不把非法位置四舍五入到附近字符。

## 词库与画师

`Replacement::CatalogTag` 接收用户从现有 [TagCatalog](../tag-engine.md) 检索选定的结果，通过 `Tag::prompt` 插入指定拼写；不将翻译标签当模型输入，不自动添加分隔符。未核实的词仅按用户原文编辑。

`Replacement::ArtistWeight` 仅用于取自词库的独立画师，要求选区包含该词现有完整权重。复用 `novelai_prompt::editable_artists` 和 `WeightedArtist::with_weight`，并重新解析替换结果。不同画师、共享权重组、语法不完整或无法安全往返时拒绝修改；同名出现多次只改选中那处。数值用百分之一为单位，例如 85 表示 0.85。1–10000 为此编辑器正权重操作范围，不是服务商限制。原值相同保留原拼写。

[NovelAI 官方文档](https://docs.novelai.net/en/image/strengthening-weakening/) 标注数字权重适用于 V4 及以上。这里沿用已有 NovelAi 写词模式，不宣称特定版本可发请求，也不会把此规则应用到 Anima。Anima 保留原文及现有独立写词逻辑。

## 验证与边界

```sh
cargo test --locked -p huige-core --test prompt_edit
cargo test --locked -p huige-core -p huige-cli
```

测试使用临时 SQLite、内置词库和合成文案。覆盖双连接事件与撤销、过期预览、显式清空、中文标签、重复画师、数字结尾歧义、锁词与 Unicode 边界。仅验证 Core 接口，不等同于完成 NSH 编辑器接线、Windows 输入法、模型调用或实机验收。
