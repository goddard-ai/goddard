import { expect, test } from "bun:test";
import {
  mkdtempSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { HotReload, styleEdit } from "./dev-hot-reload";

test("only existing style literals can change inside a live window", () => {
  const view = "div().px(px(8.0)).gap(px(4.0)).bg(rgb(0xaabbcc))";
  expect(
    styleEdit(view, "div().px(px(12.0)).gap(px(6.5)).bg(rgb(0x220011))"),
  ).toBe(true);
  for (const change of [
    view.replace(".gap", ".w"),
    view.replace("8.0", "self.width"),
    view.replace("8.0", "8.0)).child(other).px(px(7.0"),
    view + ".h(px(10.0))",
    "struct State { field: u8 }\n" + view,
  ])
    expect(styleEdit(view, change)).toBe(false);
});

test("the patcher never sees structural edits, and only GPUI can acknowledge a patch", async () => {
  const root = mkdtempSync(join(tmpdir(), "goddard-hot-"));
  const file = "src/view.rs";
  const snapshot = join(root, "temp/hot-reload/workspace", file);
  const before = "struct State(u8); fn draw() { div().gap(px(8.0)); }";
  const after = before.replace("8.0", "12.0");
  const hot = new HotReload(root, () => {});
  try {
    mkdirSync(join(root, "src"));
    mkdirSync(join(root, "temp/hot-reload/workspace/src"), { recursive: true });
    writeFileSync(snapshot, before);
    writeFileSync(join(root, file), after);
    expect(await hot.patch(file)).toBe(false);
    hot.onOutput("[gpui] GPUI hot reload connected");
    expect(await hot.patch("src/../view.rs")).toBe(false);
    const result = hot.patch(file);
    expect(readFileSync(snapshot, "utf8")).toBe(after);
    hot.onOutput("[gpui] GPUI hot reload applied");
    expect(await result).toBe(true);
    writeFileSync(join(root, file), before.replace("u8", "u64"));
    expect(await hot.patch(file)).toBe(false);
    expect(readFileSync(snapshot, "utf8")).toBe(after);
    writeFileSync(join(root, file), before);
    const failed = hot.patch(file);
    hot.onOutput("[gpui] GPUI hot reload failed: signature mismatch");
    expect(await failed).toBe(false);
  } finally {
    await hot.stop();
    rmSync(root, { recursive: true, force: true });
  }
});
