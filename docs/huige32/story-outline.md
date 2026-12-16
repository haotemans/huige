# F21 · 漫画章节与幕定位（本机只读预览）

**章节顺序与旧分镜序号分离。** 例如两幕都叫“雨”，用户把原第二幕移到预览第一章开头，按它的幕 ID 查询仍得到原第二幕及原画布。不会按标题、文字或数组的新位置推测身份。该功能不修改旧分镜 JSON、审批回执、事件或撤销栈。

## 可信宿主调用

1. 确认用户已授权本工作室，使用同一 `Store` 和 [B05 漫画项目、创作会话范围](projects.md)。旧工作室不含项目归属；不能由模型、外部清单或 ID 推断授权。
2. 读取 `Store::snapshot()`，由宿主拿到用户核对过的幕 ID 列表，按**原始顺序**显式一一对应。调用 `storyboard::outline::StoryOutline::bind`，按当前版本与完整幕格内容（包括文字框和图层）核对。幕 ID 与章节 ID 分别唯一，复用项目 ID 语法。每幕须且只能出现一次；不支持空章和空标题，空分镜只对应空列表。章节标题至多 512 个 UTF-8 字节，不含控制字符。
3. `regroup` 可以调整预览分组、章节名和阅读顺序，不改原始幕号。每次 `view` 以当前范围重验数据库快照，读取一份时点视图；批量取幕不必逐幕查库。`selected_scene_id` 仅映射真实选中的自建幕，不把样例对白当成用户分镜。`view.scene(id)` 复用现有 `SceneSnapshot`，可用于 `ScenePlan::new`，其 `scene_number()` 是旧命令要求的 1 起始序号。

```rust
use huige_core::storyboard::outline::{Chapter, StoryOutline};
// 已授权的 store / scope；reviewed 为核对过 ID 顺序的两幕快照。
let outline = StoryOutline::bind(
    &store, &scope, &reviewed, vec!["east".into(), "west".into()],
    vec![Chapter { id: "ch1".into(), title: "站台".into(),
                   scene_ids: vec!["west".into(), "east".into()] }],
)?;
let view = outline.view(&scope)?;
let first = view.scene(&view.chapters[0].scene_ids[0])?;
assert_eq!(first.scene_number(), 2);
```

视图不等于权限。切换项目、工作室、会话或收到新版本后丢弃旧视图；任何后续改稿仍需权限、以该版本走原有 Core 审批与事务。即使撤销后内容相同，旧版本绑定也不再有效。现阶段即使仅切换选中项也会要求重绑，不自动迁移。完整核验按分镜大小耗时，不适合逐帧调用。

## 复验和限制

执行 `cargo test --locked --offline -p huige-core --test story_outline`。隔离临时库覆盖同文异幕、跨连接编辑和实际回执撤销、原 JSON 完整性、章节调整失败回退、画布与提案、版本及项目范围。该接口只为 Rust 宿主提供本地预览，不持久化章节或 ID，未做正式脚本编辑、实体迁移、实际改变分镜顺序、GUI／CLI／Agent 接线、Windows 构建或实机验收。
