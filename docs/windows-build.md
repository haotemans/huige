# Windows EXE：下载、构建与验收

## 下载便携版

从 [Windows EXE 工作流](https://github.com/haotemans/huige/actions/workflows/windows-build.yml) 选择目标提交对应的成功运行，下载 `huige-windows-portable-x64`。解压全部文件后双击 `huige.exe` 或 `Start-Huige.cmd`，不要只复制 EXE。包内含 `README.txt`、素材示例、可选词库安装脚本和版本号，不内置词库数据。

GitHub CLI 用户可以使用：

```powershell
$RunId = Read-Host '输入 Windows EXE 的 Actions 运行编号'
gh run download $RunId -R haotemans/huige -n huige-windows-portable-x64 -D dist/portable
```

便携版以 EXE 同目录的 `portable.flag` 为标记，素材、出图、分镜与词库留在 `data`，GUI 导出到 `data/exports`。便携模式不采用可能指向其他目录的 `HUIGE_TAG_DB`，也不会迁移普通版在 `%LOCALAPPDATA%\Huige` 中的数据。搬家前先关闭程序，再复制整个目录；升级时解压到新目录并保留旧版 `data`。运行 `huige.exe --data-dir` 可查看当前数据目录。CI 使用移到含空格路径的 EXE 核对带与不带标记时的数据目录，不等同于打开 GUI 实机验收。

## 单 EXE 试用

1. 登录有仓库访问权限的 GitHub 账号，打开 [Windows EXE 工作流](https://github.com/haotemans/huige/actions/workflows/windows-build.yml)。
2. 选择目标提交的成功运行。试用某个 PR 时，核对运行所属 PR 和提交，不要下载不包含它的 main 构建。
3. 在 Artifacts 下载 `huige-windows-x64`，把 `huige.exe` 解压到项目的 `dist` 目录，双击运行。此路径不要求安装 Rust 或 Visual Studio。

已登录 GitHub CLI 时，也可以从项目根目录精确下载一个运行的产物：

```powershell
$RunId = Read-Host '输入目标 Windows EXE 的 Actions 运行编号'
gh run download $RunId -R haotemans/huige -n huige-windows-x64 -D dist
```

`scripts/download-dist.ps1` 则下载 main 最近一次成功的版本；如果最新一次失败，脚本可能取到旧版。不要用它测试未合并的改动。

## 从源码运行

Windows x64 使用 Rust stable、MSVC x64/x86 生成工具和 Windows SDK。在 Visual Studio Installer 选择「使用 C++ 的桌面开发」，安装后重新打开 **Developer PowerShell for VS**，切到仓库根目录：

```powershell
where.exe link.exe
cargo run --locked
```

若 `link.exe` 找不到，先确认工具组件已装，并且当前终端加载了 VS 开发环境。发布构建若报告找不到着色器编译器 `fxc.exe`，将 `GPUI_FXC_PATH` 指向已安装的 Windows SDK 中该程序的完整路径。

```powershell
cargo test --locked -p huige-core
cargo run --locked -- --export-demo sample-4k.png
```

命令行导出是 3072 × 4096 的四格样张检查，不启动窗口，不覆盖已有文件。Windows EXE 工作流在 main 推送、面向 main 的 PR 或手动触发时运行，不定时。CI 用 Pillow 生成多尺寸 ICO、用 Windows SDK 的 `rc.exe` 将 57 号色环嵌入发布 EXE；普通 `cargo build` 不做这一步。

## 实机验收

云团日记：打开顶栏日记，测试中文、多行保存和重启后查看。写未保存草稿后切日应被拦住；返回工作台再进入应保留草稿。在两份程序指向同一数据时，旧版本保存应提示冲突，不覆盖已保存的日记。

记录 EXE 对应的提交、Windows 版本、显示缩放和结果。CI 编译不能代替以下检查：

- 打开 EXE，核对色环图标、白色界面、顶栏图标提示及工作区切换。
- 插画页导入 PNG，检查画布缩放、拖拽、「适应窗口」和属性里的文件信息；检查最近图片能折叠、点选、翻看，且输入框有焦点时方向键不切图；试用不同窗口尺寸与 100% / 150% 显示缩放。
- 资产中心预览导入图，退出重开后检查图仍在；导出四格 PNG 后检查「出图」归档。
- 安装离线词库后断网，在「角色」里搜「初音未来」，确认能加到提示词。试用微软拼音输入及候选确认，检查是否出现多余字母或丢字。四格模板仍保留 20 字渲染限制。
- 在插画、漫画、风格实验室和资产中心分别点顶栏 Agent 图标；确认右栏切换不改变当前工作区。输入一段草稿，关闭和重开确认草稿保留；检查 Esc、关闭按钮与返回焦点，右侧不再出现 Agent 标签。
- 用顶栏「配置设置」打开对话模型表单。在 100% / 150% 缩放及窄窗口检查三项空输入框均横向展开、可用 Tab 依次进入并能滚动。用占位测试值检查密钥遮蔽、更改地址清空密钥；点返回后应保留画布和未发送草稿。未填完时点发送，只应打开配置页，不联网或自动重发。
