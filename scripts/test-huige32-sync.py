#!/usr/bin/env python3
"""Offline, black-box CLI acceptance. See test-huige32-sync.md for coverage limits."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import hashlib
import json
from math import ceil
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tempfile
import threading
import time

TIMEOUT = 10
NOTE = "第 1 格：窗外的雨停了。"
PROMPTS = ("手动草稿：云海 🌦", "另一份草稿：明月 🌙")
NEGATIVE = "保留换行\n与标点，勿覆盖"


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def prompt(value):
    return json.dumps({"op": "prompt", "positive": value, "negative": NEGATIVE},
                      ensure_ascii=False)


class Cli:
    """Only CLI protocol here. No writes to SQLite, screenshots or GUI automation."""

    def __init__(self, source, root):
        self.exe = root / ("huige-cli" + (".exe" if os.name == "nt" else ""))
        shutil.copyfile(source, self.exe)
        self.exe.chmod(0o700)
        with self.exe.open("rb") as binary:
            self.sha256 = hashlib.file_digest(binary, "sha256").hexdigest()
        # Never inherit API credentials, desktop sessions or application data paths.
        env = {key: os.environ[key] for key in ("SystemRoot", "WINDIR") if key in os.environ}
        env.update(dict.fromkeys(("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA",
                                  "XDG_DATA_HOME", "TEMP", "TMP", "TMPDIR"), str(root)))
        env["LANG"] = "C.UTF-8"
        self.opts = dict(cwd=root, env=env, stdin=subprocess.DEVNULL,
                         stdout=subprocess.PIPE, stderr=subprocess.PIPE, encoding="utf-8")
        (root / "portable.flag").write_text("H32 isolated test", encoding="ascii")
        data = subprocess.run([self.exe, "--data-dir"], timeout=TIMEOUT, check=True,
                              **self.opts).stdout.rstrip()
        require(Path(data) == root / "data", "portable root mismatch; refusing to write")

    def call(self, *args):
        return subprocess.run([self.exe, "agent", *map(str, args)], timeout=TIMEOUT,
                              **self.opts)

    def output(self, *args):
        proc = self.call(*args)
        require(proc.returncode == 0, f"{args[0]} failed: {proc.stderr}")
        return proc.stdout

    def read(self, *args):
        return json.loads(self.output(*args))

    def events(self, cursor):
        return [json.loads(line) for line in self.output("events", cursor).splitlines()]

    def reject(self, *args):
        proc = self.call(*args)
        require(proc.returncode == 1 and not proc.stdout and proc.stderr,
                f"{args[0]} did not reject cleanly: {proc.returncode}")

    @contextmanager
    def watch(self, cursor):
        # Windows select() cannot wait on anonymous pipes. Kill the child before
        # joining the reader even on timeout, so a missing event cannot hang CI.
        with ThreadPoolExecutor(1) as worker, subprocess.Popen(
            [self.exe, "agent", "watch", str(cursor)], **self.opts
        ) as proc:
            def read_one():
                line = worker.submit(proc.stdout.readline).result(timeout=TIMEOUT)
                require(line, "watch ended before delivering an event")
                return json.loads(line)
            try:
                yield read_one
            finally:
                if proc.poll() is None:
                    proc.kill()
                proc.wait(timeout=TIMEOUT)


def approval(cli):
    require(cli.read("snapshot")["version"] == 0, "unexpected preexisting studio")
    initial = cli.read("apply", 0, '{"op":"add_scene"}', "--approve")
    proposal = cli.read("comic-note", "stage", 1, 1, 1, NOTE)
    key = proposal["id"]
    require(proposal["before"] == "" and proposal["after"] == NOTE,
            "unexpected proposal contents")
    require(cli.read("comic-note", "pending") == proposal, "proposal lost on restart")
    cli.reject("comic-note", "approve", 1, key)
    require(cli.read("snapshot") == initial and not cli.events(1), "unapproved write")

    with cli.watch(0) as next_event:
        # First replayed event is a startup barrier, not a timing assumption.
        require([next_event()] == cli.events(0), "watch replay mismatch")
        args = ("comic-note", "approve", 1, key, "--approve")
        receipt = cli.read(*args)
        require(receipt == {"id": key, "applied_version": 2, "undone": False},
                "wrong receipt")
        require(cli.read(*args) == cli.read("comic-note", "receipt", key) == receipt,
                "receipt not stable after replay")
        event = next_event()
        require([event] == cli.events(1) and event["origin"] == "agent"
                and event["version"] == 2, "duplicate or missing approval event")
    state = cli.read("snapshot")
    require(state["board"]["scenes"][0]["panels"][0] == NOTE, "approval not visible")
    return key, initial, state, event


def conflict_and_undo(cli, key, initial, approved, approval_event):
    gate = threading.Barrier(2, timeout=TIMEOUT)

    def race(value):
        gate.wait()
        return cli.call("apply", 2, prompt(value), "--approve")

    with ThreadPoolExecutor(2) as workers:
        results = list(workers.map(race, PROMPTS))
    require(sorted(p.returncode for p in results) == [0, 1], "expected one winner")
    winner = next(i for i, p in enumerate(results) if p.returncode == 0)
    require("版本冲突" in results[1 - winner].stderr, "loser was not a CAS conflict")
    live = cli.read("snapshot")
    expected = dict(approved["text"], positive=PROMPTS[winner], negative=NEGATIVE)
    require(live == json.loads(results[winner].stdout) == dict(approved, version=3, text=expected),
            "concurrent edit lost or unrelated fields changed")
    cli.reject("comic-note", "undo", 3, key, "--approve")
    cli.reject("apply", 3, prompt("x" * 16385), "--approve")
    require(cli.read("apply", 3, prompt(PROMPTS[winner]), "--approve") == live
            and cli.read("snapshot") == live and not cli.events(3),
            "no-op, bad prompt or stale undo modified state")

    undo = cli.read("apply", 3, '{"op":"undo_revision","version":3}', "--approve")
    require(undo == dict(approved, version=4), "targeted undo lost unrelated changes")
    args = ("comic-note", "undo", 4, key, "--approve")
    receipt = cli.read(*args)
    require(receipt["undone"] is True and cli.read(*args) == receipt
            and cli.read("snapshot") == dict(initial, version=5), "undo replay mismatch")
    events = cli.events(2)
    require(cli.events(1) == [approval_event, *events], "undo rewrote the committed event")
    require([(e["version"], e["undo_of"]) for e in events] == [(3, None), (4, 3), (5, 2)],
            "reconnected cursor lost edits or duplicated undo")


def resume(cli):
    # Cross the 128-event store page boundary. Each write reopens the store.
    elapsed = []
    for cursor in range(5, 134):
        start = time.perf_counter_ns()
        updated = cli.read("apply", cursor, prompt(f"分格 {cursor}"), "--approve")
        elapsed.append(time.perf_counter_ns() - start)
        require(updated["version"] == cursor + 1, "wrong revision")
    history = cli.events(5)
    require([e["version"] for e in history] == list(range(6, 135)), "page gap/duplicate")
    require(cli.events(132) == history[-2:] and not cli.events(134), "cursor mismatch")
    with cli.watch(132) as next_event:
        require([next_event(), next_event()] == history[-2:], "watch resume mismatch")
    require(cli.read("snapshot") == updated, "restart lost final edit")
    elapsed.sort()
    count = len(elapsed)
    return {"samples": count, "p50_ms": elapsed[ceil(0.5 * count) - 1] / 1e6,
            "p95_ms": elapsed[ceil(0.95 * count) - 1] / 1e6}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path, help="trusted huige-cli executable (copied, not moved)")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="Huige H32 ") as directory:
        cli = Cli(args.cli.resolve(strict=True), Path(directory).resolve())
        conflict_and_undo(cli, *approval(cli))
        timing = resume(cli)
    print(json.dumps({"suite": "H32-headless-cli", "result": "PASS",
                      "host": platform.system(), "machine": platform.machine(),
                      "cli_sha256": cli.sha256, "process_apply": timing,
                      "final_version": 134}))


if __name__ == "__main__":
    main()
