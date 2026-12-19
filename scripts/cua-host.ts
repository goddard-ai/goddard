// Build the pinned Cua SDK with its native host/cursor entrypoints exposed.
// Keep its dependency graph and lockfile isolated from Goddard's GPUI workspace.
import { $ } from "bun";
import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import {
  cp,
  mkdir,
  mkdtemp,
  readFile,
  rename,
  rm,
  writeFile,
} from "node:fs/promises";
import { join, resolve } from "node:path";
import { wakuCacheDir } from "./cache-dir";

const root = resolve(import.meta.dir, "..");
const revision = "d7c182f4d8b3c8adba82927a1d61797c23802313";
const version = "0.78.0";

// The cargo target triple when cross-building; the default compiles for the
// host, which is what the dev watcher wants.
export async function prepareCuaHost(targetTriple?: string): Promise<string> {
  const extension = await readFile(
    join(root, "resources/computer-use/cua-host.rs"),
    "utf8",
  );
  const header = await readFile(
    join(root, "resources/computer-use/cua-host.h"),
    "utf8",
  );
  const compiler = await $`rustc -vV`.quiet().text();
  // Rust's debuginfo stripping can misalign Mach-O LINKEDIT string pools,
  // making proc-macro dylibs unloadable on macOS 27 (rust-lang/rust#157750).
  const buildEnv = {
    ...process.env,
    ...(process.platform === "darwin"
      ? { CARGO_PROFILE_RELEASE_STRIP: "none" }
      : {}),
  };
  const key = createHash("sha256")
    .update(revision + extension + header + compiler + (targetTriple ?? "host"))
    .update(buildEnv.CARGO_PROFILE_RELEASE_STRIP ?? "")
    .digest("hex");
  const cache = join(wakuCacheDir(), "cua-host");
  const destination = join(cache, key);
  const library =
    process.platform === "darwin"
      ? "libcua_driver_sdk.dylib"
      : process.platform === "win32"
        ? "cua_driver_sdk.dll"
        : "libcua_driver_sdk.so";
  if (existsSync(join(destination, library))) return destination;
  await mkdir(cache, { recursive: true });
  const source = join(cache, revision);
  if (!existsSync(join(source, "libs/cua-driver/rust/Cargo.lock"))) {
    const staging = await mkdtemp(join(cache, ".source-"));
    try {
      await $`git clone --depth 1 --branch ${`cua-driver-rs-v${version}`} --filter=blob:none --sparse https://github.com/trycua/cua.git ${staging}`.quiet();
      if (
        (await $`git -C ${staging} rev-parse HEAD`.quiet().text()).trim() !==
        revision
      )
        throw new Error("Cua source revision mismatch");
      // Cargo resolves every workspace member, including the CLI's shared crates.
      await $`git -C ${staging} sparse-checkout set libs/cua-driver/rust libs/cua-driver/contract libs/cua/crates/cua-telemetry libs/cua/crates/cua-agent-setup libs/cua/crates/cua-home`.quiet();
      try {
        await rename(staging, source);
      } catch (error) {
        if (!existsSync(join(source, "libs/cua-driver/rust/Cargo.lock")))
          throw error;
      }
    } finally {
      await rm(staging, { recursive: true, force: true });
    }
  }
  const abi = join(
    source,
    "libs/cua-driver/rust/crates/cua-driver-sdk/src/abi.rs",
  );
  const upstream =
    await $`git -C ${source} show ${`${revision}:libs/cua-driver/rust/crates/cua-driver-sdk/src/abi.rs`}`
      .quiet()
      .text();
  const extended = `${upstream}\n${extension}`;
  if ((await readFile(abi, "utf8")) !== extended)
    await writeFile(abi, extended);
  const target = join(cache, "target");
  console.error("Building Cua SDK native cursor host...");
  await $`cargo build --locked --release --manifest-path ${join(source, "libs/cua-driver/rust/Cargo.toml")} --target-dir ${target} --package cua-driver-sdk ${targetTriple ? ["--target", targetTriple] : []}`.cwd(
    join(source, "libs/cua-driver/rust"),
  ).env(buildEnv);
  if (existsSync(join(destination, library))) return destination;
  const staging = await mkdtemp(join(cache, ".host-"));
  try {
    await cp(
      join(target, ...(targetTriple ? [targetTriple] : []), "release", library),
      join(staging, library),
    );
    await cp(
      join(source, "libs/cua-driver/rust/include/cua_driver_abi.h"),
      join(staging, "cua_driver_abi.h"),
    );
    await writeFile(join(staging, "cua-host.h"), header);
    try {
      await rename(staging, destination);
    } catch (error) {
      if (!existsSync(join(destination, library))) throw error;
    }
  } finally {
    await rm(staging, { recursive: true, force: true });
  }
  return destination;
}

if (import.meta.main) console.log(await prepareCuaHost());
