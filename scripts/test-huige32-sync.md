# H32 · 无窗口跨进程回归

仅需 Python 3.11+ 标准库和可信的独立 `huige-cli`。在仓库根目录：

```sh
cargo build --locked -p huige-cli
python3 scripts/test-huige32-sync.py target/debug/huige-cli
```

脚本将**仅此可执行文件**复制到新的临时便携目录，清空继承的应用环境变量，校验 `--data-dir` 后才发命令。测试只使用内置的合成文字，不打开现有项目、不发送模型请求、不直接操作 SQLite。临时目录必须可运行程序；Linux 如 `/tmp` 禁止执行，请先把 `TMPDIR` 指向可执行的测试目录。

## 一条端到端回归，不重复累计断言或重跑次数

- v0→v1：新建场景。另一个进程恢复待确认提案；未批准的写入不改变业务快照或事件。
- v2：持续订阅先读到 v1 再触发审批。重放同一审批 ID 仍只有一个 Agent 事件，持久回执和 `watch`、`events` 一致。
- v3：断开订阅；两个写进程用同一版本同时竞争，必须恰有一个成功，另一个明确报告版本冲突。错误撤销、超长提示词、相同值重写均不产生事件；中英文、换行和表情必须原样保存。
- v4→v5：先撤销新修改，再按回执撤销旧备注。重复撤销不追加事件；核对完整快照、`undo_of` 和原审批事件不变。
- v6→v134：129 笔独立进程写入跨越 128 条分页边界；从 v132 重新启动订阅只应读到 v133、v134，重启后快照一致。

成功时输出一行 JSON，含运行平台、**所测二进制** SHA-256、最终版本及 129 次调用的最近秩 P50/P95（毫秒）。测量从进程启动前至 JSON 解码后，包含进程启动及数据库重开，不是纯事务耗时、GUI 刷新或模型延迟。失败非零退出。它不验证生成请求去重、真实模型、身份认证、图形界面或输入法；`--approve` 只是受信宿主的显式批准参数。

## Windows x64 待验证

只有获得提交、推送与 CI 授权后才核对新构建。使用**新的空目录**下载对应运行产物，在 Windows 仓库根目录执行（不是启动用户的旧工作区）：

```powershell
gh run download $RunId -R haotemans/huige -n huige-windows-portable-x64 -D $FreshDir
Get-Content (Join-Path $FreshDir VERSION.txt)
$cli = Join-Path $FreshDir huige-cli.exe
Get-FileHash $cli -Algorithm SHA256
py -3.12 scripts/test-huige32-sync.py $cli
```

核对运行编号、产物 ID 与摘要、`Source`（分支头）、`Build`（实际检出，PR 时可能为预合并 SHA）和脚本报告的 CLI 哈希。基线 `windows-build.yml` 打包的是 GPUI，不是 NSH。CLI 通过也不代表 NSH 已打包或已在 Windows 运行。

另行使用新 NSH 产物、隔离数据及真实窗口验证：界面修改→Agent 读回，Agent 修改→控件刷新，拼音候选未提交时后台更新不覆盖且不抢焦点，100%/150%/200% 缩放、窄窗堆叠与键盘操作，关闭后重开。保留对应产物信息、截图与事件记录，不用模拟鼠标或旧版截图替代。
