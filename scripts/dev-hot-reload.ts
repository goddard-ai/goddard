import { $ } from "bun";
import {
  appendFileSync,
  mkdirSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { stripVTControlCharacters } from "node:util";
import { wakuCacheDir } from "./cache-dir";
import { readBuildLines } from "./dev-build-output";

// A successful dx patch says nothing about layout compatibility. Only change
// numeric literals passed to existing GPUI style calls, preserving the rest of
// the file byte for byte. Never let dx watch the working tree directly.
export function styleEdit(before: string, after: string): boolean {
  const size =
    /(\.(?:p[xytrbl]?|m[xytrbl]?|gap(?:_[xy])?|(?:min_|max_)?[wh]|size|text_size|rounded|border|top|bottom|left|right)\(px)\(\d+\.\d+\)\)/g;
  const color =
    /(\.(?:bg|text_color|border_color)\(rgba?)\(0x[\da-fA-F]{6,8}\)\)/g;
  const mask = (source: string) =>
    source.replace(size, "$1(0.0))").replace(color, "$1(0x000000))");
  return before !== after && mask(before) === mask(after);
}

// Pin both the archive and the cached executable. Homebrew's dx can be Deno.
const release =
  "https://github.com/DioxusLabs/dioxus/releases/download/v0.7.10/dx-aarch64-apple-darwin.tar.gz";
const archiveHash =
  "342c92bc33dca60dadd725ed5e249923f049ae2e1e50b7477f4968d56695b425";
const binaryHash =
  "1ce376dac262d8a2edff69c64e1730b01be28a9c5606d4a65e4bf60e3dcbb8d5";

async function digest(path: string) {
  return new Bun.CryptoHasher("sha256")
    .update(await Bun.file(path).arrayBuffer())
    .digest("hex");
}

async function cli(base: string) {
  const dx = join(base, "dx");
  if ((await Bun.file(dx).exists()) && (await digest(dx)) === binaryHash)
    return dx;
  const archive = join(base, "dx.tar.gz");
  try {
    await $`curl -fsSL --max-time 120 -o ${archive} ${release}`;
    if ((await digest(archive)) !== archiveHash)
      throw new Error("Unexpected dx archive checksum");
    await $`tar -xzf ${archive} -C ${base} dx`;
    if ((await digest(dx)) !== binaryHash)
      throw new Error("Unexpected dx executable checksum");
    return dx;
  } finally {
    rmSync(archive, { force: true });
  }
}

export class HotReload {
  private readonly base: string;
  private readonly workspace: string;
  private server?: ReturnType<typeof Bun.spawn>;
  private connected = false;
  private stopped = false;
  private pending?: (applied: boolean) => void;
  private patches = 0;

  constructor(
    private root: string,
    private log: (message: string) => void,
  ) {
    this.base = join(root, "temp/hot-reload");
    this.workspace = join(this.base, "workspace");
  }

  async start(sourceBundle: string) {
    const { base, workspace } = this;
    const target = join(base, "target");
    const bin = join(
      target,
      "dx/goddard-hot/debug/macos/GoddardHot.app/Contents/MacOS",
    );
    const identity =
      process.env.GODDARD_CODESIGN_IDENTITY ||
      readFileSync(
        join(wakuCacheDir(), "codesign/debug-identity"),
        "utf8",
      ).trim();
    if (!identity || identity === "-")
      throw new Error("A development signing identity is required");
    mkdirSync(workspace, { recursive: true });
    const dx = await cli(base);
    if (this.stopped) throw new Error("Launch cancelled");
    // Only these inputs are visible to the patcher. Skip symlinks, including
    // the mbx target, and keep incremental outputs across launches.
    const inputs = [
      ".cargo",
      "Cargo.toml",
      "Cargo.lock",
      "build.rs",
      "src",
      "assets",
      "resources",
      "locales",
      "scripts",
      "crates",
    ];
    await $`rsync -rt --checksum --delete ${inputs} ${workspace}/`
      .cwd(this.root)
      .quiet();
    appendFileSync(
      join(workspace, ".cargo/config.toml"),
      "\n[profile.desktop-dev.package.waku]\nopt-level = 0\ndebug = false\n",
    );
    if (this.stopped) throw new Error("Launch cancelled");
    // Reserve a candidate loopback port independently in each worktree.
    // dx reports a bind error if another process claims it before startup.
    const socket = Bun.listen({
      hostname: "127.0.0.1",
      port: 0,
      socket: { data() {} },
    });
    const port = String(socket.port);
    socket.stop(true);
    // The compiler caches its environment. Pass daemon credentials only to
    // the signed application, never to the build or patch server.
    const env = Object.fromEntries(
      Object.entries(process.env).filter(
        ([name]) => !name.startsWith("GODDARD_") && !name.startsWith("DIOXUS_"),
      ),
    );
    const server = (this.server = Bun.spawn(
      [
        dx,
        "serve",
        "--addr",
        "127.0.0.1",
        "--port",
        port,
        "--macos",
        "--hot-patch",
        "--interactive=false",
        "--locked",
        "-p",
        "goddard-hot",
        "--bin",
        "goddard-hot",
        "--features",
        "hot-reload",
      ],
      {
        cwd: workspace,
        stdin: "ignore",
        stdout: "pipe",
        stderr: "pipe",
        env: {
          ...env,
          PATH:
            join(workspace, "scripts/hot-reload/bin") + ":" + process.env.PATH,
          MBX_DISABLE: "1",
          CARGO_TARGET_DIR: target,
          GODDARD_PATCH_DIR: bin,
          GODDARD_PATCH_IDENTITY: identity,
        },
      },
    ));
    let timer: ReturnType<typeof setTimeout>;
    const build = await new Promise<string>((resolve, reject) => {
      timer = setTimeout(
        () => reject(new Error("Timed out waiting for the patch server")),
        15 * 60_000,
      );
      const line = (raw: string) => {
        const message = stripVTControlCharacters(raw);
        const ready = message.match(/GODDARD_HOT_READY (\d+) (\d+)/);
        if (ready && ready[1] === port) resolve(ready[2]!);
        if (/Build failed|Failed to bind|ERROR/.test(message)) {
          this.log(message);
          reject(new Error("dx build failed"));
          this.pending?.(false);
        }
      };
      void readBuildLines(server.stdout, line).catch(reject);
      void readBuildLines(server.stderr, line).catch(reject);
      void server.exited.then(() => {
        reject(new Error("dx exited before launch"));
        this.connected = false;
        this.pending?.(false);
        if (!this.stopped)
          this.log("Patch server stopped. The next edit will rebuild.");
      });
    }).finally(() => clearTimeout(timer));

    const bundle = join(base, "Goddard Debug.app");
    const exe = join(bundle, "Contents/MacOS/Goddard Debug");
    // Never merge stale resources or helpers from a previous debug lane.
    rmSync(bundle, { recursive: true, force: true });
    await $`ditto ${sourceBundle} ${bundle}`.quiet();
    await $`cp ${join(bin, "goddard-hot")} ${exe}`;
    await $`codesign --force --options runtime --entitlements ${join(workspace, "scripts/goddard.entitlements")} --sign ${identity} ${bundle}`.quiet();
    await $`codesign --verify --strict ${bundle}`;
    return {
      bundle,
      exe,
      env: {
        GODDARD_HOT_APP: "1",
        DIOXUS_DEVSERVER_IP: "127.0.0.1",
        DIOXUS_DEVSERVER_PORT: port,
        DIOXUS_BUILD_ID: build,
      },
    };
  }

  // Only an acknowledgement from the signed application counts as success.
  onOutput(line: string) {
    if (this.stopped && line.startsWith("[gpui]")) return;
    if (line === "[gpui] GPUI hot reload connected") this.connected = true;
    else if (line === "[gpui] GPUI hot reload applied") this.pending?.(true);
    else if (line.startsWith("[gpui]")) {
      this.connected = false;
      this.pending?.(false);
    }
    this.log(line);
  }

  async patch(file: string): Promise<boolean> {
    // GPUI retains loaded libraries. Bound their lifetime and disk footprint.
    if (this.patches >= 12 && !this.stopped) {
      this.log(
        "Reached 12 patches. Rebuilding to release loaded libraries on relaunch.",
      );
      return false;
    }
    if (
      !this.connected ||
      this.pending ||
      this.stopped ||
      !/^src\/(?:[\w-]+\/)*[\w-]+\.rs$/.test(file)
    )
      return false;
    const path = join(this.workspace, file);
    const before = readFileSync(path, "utf8");
    const after = readFileSync(join(this.root, file), "utf8");
    if (before === after) return true;
    if (!styleEdit(before, after)) return false;
    this.log(`Patching ${file}…`);
    const next = join(this.base, "edit");
    writeFileSync(next, after);
    this.patches++;
    return new Promise<boolean>((resolve, reject) => {
      const timeout = setTimeout(() => {
        this.log("The app did not confirm the patch within 60 seconds.");
        this.pending?.(false);
      }, 60_000);
      this.pending = (ok) => {
        clearTimeout(timeout);
        this.pending = undefined;
        resolve(ok);
      };
      try {
        renameSync(next, path);
      } catch (error) {
        clearTimeout(timeout);
        this.pending = undefined;
        reject(error);
      }
    });
  }

  async stop() {
    this.stopped = true;
    this.pending?.(false);
    if (this.server?.exitCode === null) {
      const server = this.server;
      server.kill("SIGINT");
      const timer = setTimeout(() => server.kill("SIGKILL"), 5000);
      await server.exited.finally(() => clearTimeout(timer));
    }
  }
}
