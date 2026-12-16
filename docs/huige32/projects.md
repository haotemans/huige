# B05 · 项目与创作会话（只读）

现有 `LocalStore` 为项目预留目录；`projects/storyboard.sqlite` 的文本、分镜和事件仍属于单工作室。旧创作助手聊天记录不是项目会话。本轮不从标题、盘符、文件名、行号或聊天编号猜测归属，不为旧库自动分项目，不创建第二份数据库，也不移动原件。

## v1 清单

```json
{
  "version": 1,
  "project_id": "p1",
  "kind": "illustration",
  "sessions": [
    {"session_id": "sketch", "asset_ids": ["a1", "a2"]},
    {"session_id": "final", "asset_ids": ["a2"]}
  ]
}
```

- 一个工作室内项目 ID 唯一，不按类型分开分配。类型为 `illustration` 或 `comic`，映射到现有 `Workspace`；切换资产中心或风格实验室不构成新项目。会话 ID 只在所在项目内唯一。
- 所有 ID 区分大小写，限 1–128 个 ASCII 字母、数字、下划线或连字符，首字符必须是字母或数字。ID 不是文件名、权限或密钥，不能拼成路径。旧图库 `GalleryItem.original` 不是资产 ID；稳定 ID 由可信宿主提供。
- JSON 上限 512 KiB，建议宿主读入时先限长。1–512 个会话，合计最多 8192 次引用。字段严格匹配，不接受位置数组、重名键、重复会话或额外字段。未识别版本/字段拒绝而不做有损转换。
- 清单只有依赖元数据，不含原图、路径、正文、模型请求、权限和凭据。保留引用顺序及重复项，不合并抽卡记录。

## 宿主调用

1. 本机预检：`project::preview_import(bytes, &occupied_projects, &available_assets)`。由宿主传入已占用项目 ID 和允许本次预检访问的资产 ID，不能向模型暴露全库存在性查询。项目同名 ID 直接返回 `AlreadyExists`，不提供覆盖选项。返回总引用数、不同资产数和未解决 ID（未授权、离线、缺失不区分）。预检不是导入授权，不落盘。后续如接写入，必须在同一事务中重验冲突和权限。
2. 宿主授权当前对象后，通过 `ProjectScope::new(kind, project_id, session_id)` 固定上下文。不得依据外部清单或模型回答授予权限。`scope.session_assets(bytes, &available_assets)` 用于可信清单；核对类型、项目、会话以及该会话所有资产，失败不返回部分结果。
3. 在同一个工作室、已验证的绑定内，`scope.generation_changes(&store, after)` 复用 [A04 的队列游标](generation-queue.md)。切换工作室、项目或会话后从 0 重放。宿主可将 `project_id()`、`session_id()` 传给 G26 焦点和 A04 键，仍须独立校验焦点版本、操作 ID 和授权；范围对象本身不允许生图或访问其他工作室。

## 复验和限制

```sh
cargo test --locked -p huige-core --lib project::tests
cargo test --locked -p huige-core --test project
```

用内存清单和临时 SQLite 验证冲突、越界、同 ID 跨项目隔离、会话隔离、重复引用、缺失引用、重开队列、游标及工作室版本不变。无模型调用。不是完整的跨项目数据隔离或打包实现：持久项目注册、工作区切换与权限绑定、资产解析、历史范围选择、导入写回及 GUI/CLI 接线尚未完成。
