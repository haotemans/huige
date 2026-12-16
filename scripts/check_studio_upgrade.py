"""Cross-process regression with two *local* huige-cli builds. Never open a user profile."""

import argparse
import json
import shutil
import sqlite3
import subprocess
import tempfile
from pathlib import Path


def call(exe, *args):
    return subprocess.check_output([str(exe), *args], encoding="utf-8", timeout=15).strip()


def agent(exe, *args):
    return json.loads(call(exe, "agent", *args))


def version(db):
    return db.execute("PRAGMA user_version").fetchone()[0]


def records(db):
    return [
        db.execute(f"SELECT * FROM {table} ORDER BY 1").fetchall()
        for table in ("storyboard", "studio", "events", "comic_note_approvals")
    ]


def verify(root, baseline, candidate, intermediate):
    old = root / ("old" + baseline.suffix)
    new = root / ("new" + candidate.suffix)
    shutil.copy(baseline, old)
    shutil.copy(candidate, new)
    (root / "portable.flag").write_text("Huige migration test", encoding="utf-8")
    clients = [old, new]
    if intermediate:
        middle = root / ("v1" + intermediate.suffix)
        shutil.copy(intermediate, middle)
        clients.append(middle)
    for exe in clients:
        if Path(call(exe, "--data-dir")).resolve() != root / "data":
            raise RuntimeError("CLI did not select the isolated portable data directory")

    agent(old, "apply", "0", '{"op":"prompt","positive":"雾中灯塔","negative":"blur"}', "--approve")
    agent(old, "apply", "1", '{"op":"add_scene"}', "--approve")
    pending = agent(old, "comic-note", "stage", "2", "1", "1", "旧提案")
    original = agent(old, "snapshot")
    db = sqlite3.connect(root / "data/projects/storyboard.sqlite")
    try:
        original_records = records(db)
        assert version(db) == 0, "baseline must be the unversioned PR #12 CLI"
        if intermediate:
            assert agent(middle, "snapshot") == original
            assert version(db) == 1 and records(db) == original_records
        assert agent(new, "snapshot") == original
        assert version(db) == 2 and records(db) == original_records
        if intermediate:
            blocked = subprocess.run(
                [str(middle), "agent", "snapshot"], capture_output=True, timeout=15
            )
            assert blocked.returncode != 0 and version(db) == 2 and records(db) == original_records
        assert agent(new, "comic-note", "pending") == pending
        approve = ("comic-note", "approve", "2", str(pending["id"]), "--approve")
        receipt = agent(new, *approve)
        assert agent(old, *approve) == receipt and receipt["applied_version"] == 3
        assert agent(old, "snapshot") == agent(new, "snapshot")
        undo = agent(old, "comic-note", "undo", "3", str(pending["id"]), "--approve")
        assert undo["undone"]
        final = agent(new, "snapshot")
        assert final == agent(old, "snapshot")
        assert final["version"] == 4
        assert final["board"] == original["board"] and final["text"] == original["text"]
    finally:
        db.close()


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O; assertions are required")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--intermediate", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        verify(Path(temp).resolve(), args.baseline, args.candidate, args.intermediate)
    route = "0 -> 1 -> 2, v1 rejects v2" if args.intermediate else "0 -> 2"
    print(f"PASS: PR #12 CLI to candidate and back, schema {route}, receipt v3, undo v4")
