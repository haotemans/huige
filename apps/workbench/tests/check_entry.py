"""Linux-only real App.tsx headless smoke. Uses a fresh, disposable profile."""
from pathlib import Path
import os
import sqlite3
import subprocess
import sys
import tempfile


def main():
    if sys.platform != "linux":
        raise SystemExit("Requires Linux XDG isolation; do not run on a personal profile.")
    app = Path(__file__).resolve().parents[1]
    with tempfile.TemporaryDirectory(prefix="huige-test-entry-") as tmp:
        data = Path(tmp) / "data"
        env = dict(os.environ, XDG_DATA_HOME=str(data))
        env.pop("HUIGE_OFFLINE_SAMPLE", None)
        target = Path(env.get("CARGO_TARGET_DIR") or (Path(tmp) / "target"))
        if not target.is_absolute() or (target / "debug/portable.flag").exists():
            raise SystemExit("Use an absolute, non-portable isolated test target.")
        env["CARGO_TARGET_DIR"] = str(target)

        def steps(script, *, sample=False):
            subprocess.run(
                ["nsh", "test", "App.tsx"],
                cwd=app,
                env={**env, "HUIGE_OFFLINE_SAMPLE": "1"} if sample else env,
                input='await app.waitUntil(() => app.enabled("positive"));\n' + script,
                text=True,
                check=True,
            )

        steps("""
if (!app.shows("text:离线测试 · 退出清空")) throw Error("missing sample label");
await app.type("positive", "山");
await app.waitUntil(() => app.enabled("label:生成测试色卡"));
await app.keyboard.press("mod+shift+g");
await app.waitFor("label:离线测试色卡 · v1");
if (!app.shows("output-preview")) throw Error("missing sample chart");
""", sample=True)
        if (data / "Huige").exists():
            raise RuntimeError("sample touched the normal profile")

        steps("""
if (app.shows("text:离线测试 · 退出清空") || app.shows("label:生成测试色卡"))
  throw Error("sample controls enabled in normal mode");
await app.clear("positive");
await app.type("positive", "雪山，暮色");
await app.waitUntil(() => app.enabled("label:撤销最近的提示词修改"));
await app.keyboard.press("mod+shift+g");
await app.wait(250);
if (app.shows("output-preview")) throw Error("sample command leaked");
""")
        steps("""
if (app.value("positive") !== "雪山，暮色") throw Error("prompt lost on process restart");
if (!app.enabled("label:撤销最近的提示词修改")) throw Error("lost undo target");
""")
        db = data / "Huige/projects/storyboard.sqlite"
        conn = sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)
        try:
            n = conn.execute("SELECT count(*) FROM generation_events").fetchone()[0]
        finally:
            conn.close()
        if n or (data / "Huige/assets/gallery/outputs").exists():
            raise RuntimeError("normal mode produced image work")
        print("PASS: explicit sample isolated; normal prompt and undo survive restart; zero jobs.")


if __name__ == "__main__":
    main()
