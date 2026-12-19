import { createConnection } from "node:net";

// macOS can allow 127.0.0.1 and 0.0.0.0 listeners on the same port.
// The more specific listener then takes new desktop and agent connections
// meant for the wildcard listener, even though both binds succeeded.
export async function checkDaemonPort(host: string, port: number): Promise<void> {
  if (host !== "127.0.0.1" && host !== "0.0.0.0" && host !== "localhost") return;
  await new Promise<void>((resolve, reject) => {
    const socket = createConnection({ host: "127.0.0.1", port });
    socket.once("connect", () => {
      socket.destroy();
      reject(new Error(`Loopback port ${port} is already in use`));
    });
    socket.once("error", (error: NodeJS.ErrnoException) => {
      if (error.code === "ECONNREFUSED") resolve();
      else reject(error);
    });
    socket.setTimeout(500, () => {
      socket.destroy();
      reject(new Error(`Timed out checking loopback port ${port}`));
    });
  });
}
