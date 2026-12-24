import { expect, test } from "bun:test";
import { createServer } from "node:net";
import { checkDaemonPort } from "./dev-daemon-port";

for (const [existing, candidate] of [["0.0.0.0", "127.0.0.1"], ["127.0.0.1", "0.0.0.0"]] as const) {
  test(`a ${candidate} daemon skips a port already serving ${existing}`, async () => {
    const server = createServer((socket) => socket.destroy());
    await new Promise<void>((resolve, reject) => {
      server.once("error", reject);
      server.listen(0, existing, resolve);
    });
    const address = server.address();
    if (!address || typeof address === "string") throw new Error("Expected TCP listener");
    try {
      await expect(checkDaemonPort(candidate, address.port)).rejects.toThrow("already in use");
    } finally {
      await new Promise<void>((resolve) => server.close(() => resolve()));
    }
    await checkDaemonPort(candidate, address.port);
  });
}
