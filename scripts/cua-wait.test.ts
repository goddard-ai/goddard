import { expect, test } from "bun:test";
import { runInNewContext } from "node:vm";

test("window waits use one native request and expose only stable, compact evidence", async () => {
  const calls: unknown[] = [];
  const state = {
    status: "satisfied",
    stable: true,
    samples: 3,
    elapsed_ms: 100,
    predicates: ["private"],
  };
  const context = {
    __wakuCuaCall(method: string, args: string) {
      if (method === "tools/list")
        return JSON.stringify({
          ok: true,
          value: { tools: [{ name: "verify_state" }] },
        });
      calls.push(JSON.parse(args));
      return JSON.stringify({ ok: true, value: { structuredContent: state } });
    },
  };
  runInNewContext(
    await Bun.file(
      new URL("../src/js_repl_bootstrap.js", import.meta.url),
    ).text(),
    context,
  );
  const cua = await runInNewContext("setupComputerUseRuntime()", context);
  const target = {
    pid: 42,
    window_id: 7,
    expect: [{ window: { exists: true } }],
  };
  expect(await cua.wait_for_state(target)).toEqual({
    verified: true,
    status: "satisfied",
    samples: 3,
    elapsed_ms: 100,
  });
  expect(calls).toEqual([
    {
      name: "verify_state",
      arguments: {
        ...target,
        timeout_ms: 2000,
        stable_samples: 2,
        include_screenshot: false,
      },
    },
  ]);
  await expect(
    cua.wait_for_state({ ...target, timeout_ms: 10001 }),
  ).rejects.toThrow("timeout");
  expect(calls).toHaveLength(1);
  state.stable = false;
  expect((await cua.wait_for_state(target)).verified).toBe(false);
  state.status = "unknown";
  expect((await cua.wait_for_state(target)).verified).toBe(false);
});
