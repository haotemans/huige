import { expect, open, test } from "nsh/test";
import { change, edit, openEditor, receive, resolve, saved } from "./src/editor";

const initial = openEditor({ version: "9007199254740993", positive: "a", negative: "b" });

test("disjoint edits preserve the other field and exact revision", () => {
  const local = edit(initial, "positive", "mine");
  const remote = receive(local, { version: "9007199254740994", positive: "a", negative: "new" });
  expect(remote.text).toEqual({positive: "mine", negative: "new"});
  expect(change(remote)).toEqual({expectedVersion: "9007199254740994", positive: "mine"});
});

test("conflicts survive reconnect, require an explicit decision and allow clearing a field", () => {
  const mine = edit(initial, "positive", "");
  const remote = { version: "2", positive: "different", negative: "b" };
  const conflict = receive(mine, remote, true);
  expect(change(conflict)).toBe(null);
  expect(receive(conflict, remote).conflicts).toEqual(["positive"]);
  expect(change(resolve(conflict, "positive", "mine"))).toEqual({ expectedVersion: "2", positive: "" });
  expect(resolve(conflict, "positive", "theirs").text.positive).toBe("different");
});

test("a late save acknowledgment never replaces a newer keystroke", () => {
  const ack = saved(initial, { version: "3", positive: "typed then reverted", negative: "b" });
  expect(change(ack)).toEqual({ expectedVersion: "3", positive: "a" });
});

test("native GUI autosave → offline Agent reads → prompt refresh", async () => {
  const app = await open("./tests/Harness.tsx", { width: 1180, height: 790, platform: "windows" });
  await app.waitUntil(() => app.enabled("negative"));
  const positive = app.layout("positive-panel")!;
  const negative = app.layout("negative-panel")!;
  expect(positive.width > negative.width && positive.x < negative.x).toBe(true);
  await app.type("negative", "雾");
  await app.waitUntil(() => app.value("positive") === "雪山");
  expect(app.value("negative")).toBe("雾");
  expect(app.enabled("label:撤销最近的提示词修改")).toBe(true);
});

test("headless IME marks block refresh and narrow inputs stack", async () => {
  const app = await open("./tests/Harness.tsx", { width: 640, height: 760, platform: "windows" });
  await app.waitUntil(() => app.enabled("negative"));
  expect(app.layout("positive-panel")!.y < app.layout("negative-panel")!.y).toBe(true);
  const value = app.value("positive");
  await app.compose("positive", "xue");
  await app.wait(460);
  expect(app.enabled("label:漫画")).toBe(false);
  expect(app.value("positive")).toBe(value);
  await app.compose("positive", "");
  expect(app.enabled("label:漫画")).toBe(true);
});

test("explicit sample command uses the saved manual revision, never a composing or dirty edit", async () => {
  const app = await open("./tests/Harness.tsx", { width: 1180, height: 790, platform: "windows" });
  await app.waitUntil(() => app.enabled("negative"));
  expect(app.shows("text:离线测试 · 退出清空")).toBe(true);
  await app.type("negative", "雾");
  await app.waitUntil(() => app.value("positive") === "雪山");
  expect(app.shows("label:离线测试色卡 · v2")).toBe(false);
  await app.compose("positive", "mu");
  expect(app.enabled("label:生成测试色卡")).toBe(false);
  await app.keyboard.press("mod+shift+g");
  await app.compose("positive", "");
  await app.type("positive", "暮色");
  expect(app.enabled("label:生成测试色卡")).toBe(false);
  await app.keyboard.press("mod+shift+g");
  await app.waitUntil(() => app.enabled("label:生成测试色卡"));
  expect(app.shows("label:离线测试色卡 · v2")).toBe(false);
  await app.keyboard.press("mod+shift+g");
  await app.waitFor("label:离线测试色卡 · v3");
  const preview = app.layout("output-preview")!;
  expect(!preview.hidden && preview.width > 0 && preview.height > 0).toBe(true);
  expect(app.value("positive")).toBe("雪山暮色");
  expect(app.value("negative")).toBe("雾");
  expect(app.enabled("label:撤销最近的提示词修改")).toBe(true);
});
