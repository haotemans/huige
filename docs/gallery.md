# 绘格本地图库

「资产中心」包含「素材」和「出图」。两边都可以导入 PNG、JPEG 或 WebP，并点击缩略图预览。绘格保存独立的原图副本，关闭再打开会读取存档。预览中的「打开原图」会打开存档副本，也可以选择「在插画中打开」。

漫画工作台通过「导出 4K PNG」生成的文件也归档到「出图」。归档失败时，任务队列按钮旁显示原因，导出的原文件仍可使用。外部生成的图片可通过「导入出图」收进图库。模型自动出图的归档入口待推理后端接线。

图库根目录在绘格本地数据目录的 `assets/gallery` 下。Windows 默认是 `%LOCALAPPDATA%\Huige\assets\gallery`。按素材和出图分目录，每个条目包含原件、缩略图和名称、尺寸、时间元数据。同名文件各自保存。导入完成后才发布整个条目。

```powershell
.\huige.exe gallery import .\reference.png
.\huige.exe gallery save-output .\output.png
.\huige.exe gallery list materials
.\huige.exe gallery list outputs
.\huige.exe gallery settings .\novelai-original.png
```

命令输出 JSON。Windows 实机文件选择器、预览和外部原图打开待验收。

插画页的「最近图片」来自本地图库里的最近出图与打开记录。素材通过插画页导入，或在图库选择「在插画中打开」后进入最近列表。浏览缩略条不会打乱当前左右顺序。

选择带有可读取生成参数的 NovelAI PNG 时，缩略条右侧会出现「套用参数」。它读取存档原图的 PNG 文本元数据，已有图库条目可以直接使用。CLI 的 `gallery settings` 读取同一份数据，返回 JSON，参数缺失或超出面板支持范围时返回 `null`。当前范围为 PNG 文本中可映射到生成面板的参数。

## 原件位置检查（B06，仅本地 Rust 宿主）

已归档的图片可用 `Gallery::managed_id(&item)` 取得当前图库内的引用，再用 `gallery.managed_status(&id)` 单独检查原件是否存在。按现有子目录和原件格式定位，不扫描整库、不读缩略图、不改写 `entry.json`。支持当前导入器生成的 `materials` / `outputs`、`image-` 加六位字母数字、原件 `png` / `jpg` / `webp`。改名或手工建立的其他布局拒绝识别。相同内容多次导入可保留不同引用。ID 不是跨设备全局标识、内容哈希或访问许可。

外接目录不需要导入原图。只允许可信本地宿主提供已选择的绝对根目录，并传入本次允许查看的资产 ID 与相对路径。不同根目录使用不同的挂载实例。例如：

```rust
use huige_core::gallery::mount::{Availability, DirectoryMount};

fn selected_file(root: &std::path::Path) -> std::io::Result<Option<Availability>> {
    let mut mount = DirectoryMount::selected(root)?;
    mount.index("ref_007", "参考图/原件.PNG")?;
    Ok(mount.status("ref_007"))
}
```

- 单个内存索引最多 8,192 条，ID 沿用项目不透明标识规则。重复登记同一 ID 和路径无副作用；更改同一 ID 的路径会报冲突。相对路径使用 `/`，最多 1,024 字节、32 段、每段最多 255 字节，仅接受 PNG、JPEG、WebP 扩展名。拒绝越界路径、Windows 保留名与数据流语法。Windows 根目录只接受本机盘符格式。
- 未登记的 ID 返回 `None`。已登记项返回 `Present`（普通文件在场）、`RootUnavailable`（根目录不存在）、`Missing`（根目录存在，条目不在场）、`Blocked`（链接、重解析点或类型错误）或 `Inaccessible`（其他 I/O 错误）。没有一种状态触发删除、重建或重导入。断开后原地重连，继续对同一实例查询即可。根目录仍存在但卷已卸载时，可能显示 `Missing`。
- 查询只逐级读取文件系统元数据，不读取图片字节、解析图片或核验卷身份。路径状态可能随时变化，不能用作后续打开、上传或审批的依据；不提供防并发目录替换的文件句柄保证。不得根据导入清单、图片元数据或模型输出自行放行路径。项目引用仍须经宿主先限定可见资产，再由 `ProjectScope` 校验。
- 本轮不新增磁盘索引、监听器或桌面入口。重启时仍需宿主重新绑定目录及索引。现有图库导入、扫描及打开原图的逻辑未改。离线测试：`cargo test --offline --locked -p huige-core --test gallery_mount`，仅用临时目录与合成数据；链接测试仅 Unix，Windows 重解析点、真实磁盘拔插和 GUI 尚未实机验收。
