import { mkdir, readdir } from "node:fs/promises";
import { createHash } from "node:crypto";
import { join } from "node:path";
import { generateLinuxAppcasts } from "../../scripts/appcast-linux";
import { compareVersions, generateWindowsAppcasts, parseAppcast } from "../../scripts/appcast-windows";
import { githubReleaseDownloadUrlPrefix } from "../../scripts/appcast";
import { extractReleaseNotes } from "../../scripts/changelog";

const platforms = {
  macos: { builds: ["macos"], pointers: ["appcast.xml"] },
  linux: {
    builds: ["linux-x86_64", "linux-arm64"],
    pointers: ["appcast-linux-x86_64.xml", "appcast-linux-aarch64.xml", "latest-linux.txt"],
  },
  windows: {
    builds: ["windows-x86_64", "windows-arm64"],
    pointers: ["appcast-windows-x86_64.xml", "appcast-windows-aarch64.xml", "latest-windows.txt"],
  },
} as const;
type Platform = keyof typeof platforms;
const platformNames = Object.keys(platforms) as Platform[];

type Asset = { id: number; name: string; state: string; digest: string | null };
type Release = {
  id: number;
  tag_name: string;
  target_commitish: string;
  draft: boolean;
  immutable: boolean;
  body: string | null;
  assets: Asset[];
};

const versionPattern = /^\d+\.\d+\.\d+(?:-[\w.-]+)?$/;

function command(args: string[], input?: string, missingOk = false): string | undefined {
  const result = Bun.spawnSync(args, { stdin: input === undefined ? "ignore" : Buffer.from(input), stdout: "pipe", stderr: "pipe" });
  if (result.exitCode === 0) return result.stdout.toString().trim();
  const error = result.stderr.toString().trim();
  if (missingOk && error === "gh: Not Found (HTTP 404)") return undefined;
  throw new Error(`${args.slice(0, 2).join(" ")} failed: ${error}`);
}

export function publicationPlan(
  version: string,
  latestTag: string | undefined,
  liveVersion: string | undefined,
) {
  const stable = !version.includes("-");
  const newLatest = stable && (!latestTag || compareVersions(version, latestTag.slice(1)) > 0);
  return {
    newLatest,
    advance: stable && (!liveVersion || compareVersions(version, liveVersion) >= 0),
  };
}

export function pointerVersion(platform: Platform, contents: string): string {
  const version = platform === "macos"
    ? contents.match(/\/releases\/download\/v([^/"\s]+)\/Goddard-[^/"\s]+\.zip/)?.[1]
    : contents.trim();
  if (!version || !versionPattern.test(version)) throw new Error(`Invalid ${platform} release pointer`);
  return version;
}

export function newestVersion(versions: string[]): string | undefined {
  return versions.sort((left, right) => compareVersions(right, left))[0];
}

function packages(platform: Platform, version: string): string[] {
  const name = `Goddard-${version}`;
  const daemon = (target: string) => {
    const archive = `goddard-daemon-${version}-${target}.tar.gz`;
    return [archive, `${archive}.sha256`];
  };
  if (platform === "macos") {
    return [`${name}.dmg`, `${name}.zip`, `${name}.md`, ...daemon("aarch64-apple-darwin")];
  }
  return ["x86_64", "aarch64"].flatMap((arch) => {
    if (platform === "windows") return [`${name}-${arch}-Setup.exe`, `${name}-${arch}-pc-windows-msvc.zip`];
    const target = `${arch}-unknown-linux-gnu`;
    return [`${name}-${target}.tar.gz`, ...daemon(target)];
  });
}

function releaseNotes(sha: string, version: string): string {
  const desktop = extractReleaseNotes(command(["git", "show", `${sha}:CHANGELOG.md`])!, version);
  const mobile = extractReleaseNotes(command(["git", "show", `${sha}:CHANGELOG.mobile.md`])!, version);
  return `### Downloads\n\n<!-- release-downloads -->\n\n${desktop ?? "See CHANGELOG.md for details."}${
    mobile ? `\n\n### Mobile\n\n${mobile.replace(/^### /gm, "#### ")}` : ""
  }\n`;
}

function addDownloads(body: string, repo: string, platform: Platform, version: string): string {
  const marker = "<!-- release-downloads -->";
  const entry = `<!-- release-${platform} -->`;
  const base = `https://github.com/${repo}/releases/download/v${version}`;
  const link = (label: string, file: string) => `[${label}](${base}/Goddard-${version}${file})`;
  const downloads = {
    macos: `**macOS ${version}** — ${link("DMG", ".dmg")}`,
    linux: `**Linux ${version}** — ${link("x64 tarball", "-x86_64-unknown-linux-gnu.tar.gz")} · ${link("arm64 tarball", "-aarch64-unknown-linux-gnu.tar.gz")} · \`curl -fsSL https://raw.githubusercontent.com/${repo}/v${version}/install.sh | GODDARD_VERSION=${version} sh\``,
    windows: `**Windows ${version}** — ${link("x64 installer", "-x86_64-Setup.exe")} · ${link("arm64 installer", "-aarch64-Setup.exe")} · ${link("x64 zip", "-x86_64-pc-windows-msvc.zip")} · ${link("arm64 zip", "-aarch64-pc-windows-msvc.zip")}`,
  };
  if (!body.includes(marker)) body = `### Downloads\n\n${marker}\n\n${body}`;
  const line = `- ${downloads[platform]} ${entry}`;
  if (body.includes(entry)) {
    return body.split("\n").map((current) => current.endsWith(entry) ? line : current).join("\n");
  }
  return body.replace(marker, `${line}\n${marker}`);
}

async function publish(runId: string, platform: Platform) {
  const repo = process.env.GITHUB_REPOSITORY!;
  const root = `repos/${repo}`;
  const api = <T>(path: string, data?: object, method = "POST", missingOk = false): T | undefined => {
    const output = command(["gh", "api", `${root}/${path}`, ...(data ? ["-X", method, "--input", "-"] : [])],
      data && JSON.stringify(data), missingOk);
    return output === undefined ? undefined : JSON.parse(output);
  };
  const run = api<{
    path: string;
    head_repository: { full_name: string };
    head_sha: string;
    head_branch: string;
    event: string;
  }>(`actions/runs/${runId}`)!;
  if (run.path !== ".github/workflows/release.yml" || run.head_repository?.full_name !== repo) {
    throw new Error("Select a Release build run from this repository");
  }

  const directory = "release-artifacts";
  const download = (name: string) => command(["gh", "run", "download", runId, "-R", repo,
    "-n", name, "-D", join(directory, name)]);
  download("release-metadata");
  const { sha, version } = await Bun.file(join(directory, "release-metadata", "release.json")).json();
  if (!/^[0-9a-f]{40}$/.test(sha) || !versionPattern.test(version)) throw new Error("Invalid build metadata");
  command(["git", "merge-base", "--is-ancestor", sha, "HEAD"]);
  const manifest = command(["git", "show", `${sha}:Cargo.toml`])!;
  if (manifest.match(/^version = "([^"]+)"/m)?.[1] !== version) throw new Error("Build version does not match the commit");

  const tag = `v${version}`;
  const fromMain = run.event === "workflow_dispatch" && run.head_branch === "main";
  const fromTag = run.event === "push" && run.head_branch === tag && run.head_sha === sha;
  const fromMerge = run.event === "pull_request" && run.head_branch === "release/next" &&
    command(["git", "rev-parse", `${sha}^2`]) === run.head_sha;
  if (!(fromMain || fromTag || fromMerge)) throw new Error("Build run does not match the release commit");

  const releases: Release[] = JSON.parse(command(["gh", "api", "--paginate", "--slurp", `${root}/releases?per_page=100`])!).flat();
  let release = releases.find((item) => item.tag_name === tag);
  const latest = api<Release>("releases/latest", undefined, "GET", true);
  const tagRef = api<{ ref: string }[]>(`git/matching-refs/tags/${tag}`)!;
  if (tagRef.some((ref) => ref.ref === `refs/tags/${tag}`)) {
    const target = command(["git", "rev-parse", `refs/tags/${tag}^{commit}`]);
    if (target !== sha) throw new Error(`${tag} already points to a different commit`);
  } else if (release && (!release.draft || release.target_commitish !== sha)) {
    throw new Error(`${tag} already identifies a different release`);
  }
  if (release?.immutable) {
    throw new Error("Independent publishing requires mutable GitHub releases");
  }

  const files = packages(platform, version);
  const bundleDir = join(directory, "bundles");
  const liveDir = join(directory, "live");
  await Promise.all([mkdir(bundleDir, { recursive: true }), mkdir(liveDir, { recursive: true })]);

  for (const build of platforms[platform].builds) {
    download(build);
    const buildDir = join(directory, build);
    for (const file of await readdir(buildDir, { recursive: true })) {
      const name = file.split("/").at(-1)!;
      if (files.includes(name) || (platform === "macos" && name === "appcast.xml")) {
        const source = Bun.file(join(buildDir, file));
        await Bun.write(join(bundleDir, name), source);
      }
    }
  }
  for (const name of files) {
    if (!(await Bun.file(join(bundleDir, name)).exists())) throw new Error(`Missing build artifact ${name}`);
  }

  async function pullPointer(name: string) {
    const asset = latest?.assets.find((item) => item.name === name && item.state === "uploaded");
    if (!asset) return;
    const path = join(liveDir, name);
    if (!(await Bun.file(path).exists())) {
      command(["gh", "release", "download", latest!.tag_name, "-R", repo, "-p", name, "-O", path]);
    }
    return path;
  }

  const pointers = platforms[platform].pointers;
  const liveVersions: string[] = [];
  if (latest && !version.includes("-")) {
    for (const name of pointers) {
      const path = await pullPointer(name);
      if (!path) continue;
      const contents = await Bun.file(path).text();
      if (name === pointers.at(-1)) liveVersions.push(pointerVersion(platform, contents));
      else liveVersions.push(...parseAppcast(contents).map((item) => item.version));
    }
  }
  // A failed publish can leave an architecture's feed ahead of the text
  // pointer. The next publisher must preserve the highest live version.
  const { newLatest, advance } = publicationPlan(version, latest?.tag_name, newestVersion(liveVersions));
  const useIncoming = advance || version.includes("-");
  if (advance && !newLatest && latest?.immutable) {
    throw new Error("The latest GitHub release must permit updating compatibility feeds");
  }
  if (platform === "macos") {
    if (pointerVersion(platform, await Bun.file(join(bundleDir, "appcast.xml")).text()) !== version) {
      throw new Error("The macOS appcast does not describe this build");
    }
  } else {
    // Use the currently served history only when moving the stable OS forward.
    if (advance) {
      for (const name of pointers.slice(0, -1)) {
        const path = await pullPointer(name);
        if (path) await Bun.write(join(bundleDir, name), Bun.file(path));
      }
    }
    const generate = platform === "linux" ? generateLinuxAppcasts : generateWindowsAppcasts;
    const feeds = await generate(bundleDir, version, githubReleaseDownloadUrlPrefix(version), new Date().toUTCString());
    if (feeds.length !== 2) throw new Error("Expected signed feeds for both architectures");
    await Bun.write(join(bundleDir, pointers.at(-1)!), `${version}\n`);
  }

  if (!release) {
    release = api<Release>("releases", {
      tag_name: tag, target_commitish: sha, name: tag, draft: true,
      prerelease: version.includes("-"), body: releaseNotes(sha, version),
    })!;
  }

  async function upload(destination: Release, path: string, replace = false) {
    const name = path.split("/").at(-1)!;
    let digest: string | undefined;
    async function matches(asset: Asset | undefined) {
      if (asset?.state !== "uploaded") return false;
      if (!digest) {
        const hash = createHash("sha256");
        for await (const chunk of Bun.file(path).stream()) hash.update(chunk);
        digest = `sha256:${hash.digest("hex")}`;
      }
      return asset.digest === digest;
    }
    const remove = (asset: Asset) => command(["gh", "api", "-X", "DELETE", `${root}/releases/assets/${asset.id}`]);
    const rename = (asset: Asset, name: string) =>
      api<Asset>(`releases/assets/${asset.id}`, { name }, "PATCH");
    const assets = () => JSON.parse(command(["gh", "api", "--paginate", "--slurp",
      `${root}/releases/${destination.id}/assets?per_page=100`])!).flat() as Asset[];
    const send = (source: string) => command(["gh", "release", "upload", destination.tag_name, source, "-R", repo]);
    for (let attempt = 1; ; attempt++) {
      try {
        const all = assets();
        const existing = all.find((asset) => asset.name === name);
        const backup = all.find((asset) => asset.name === `${name}.previous`);
        const staged = all.find((asset) => asset.name === `${name}.pending`);
        if (await matches(existing)) {
          if (backup) remove(backup);
          if (staged) remove(staged);
          return;
        }
        if (!replace || (!existing && !backup && !staged)) {
          if (existing?.state === "uploaded") {
            throw new Error(`${destination.tag_name} contains different bytes for ${name}. Retry with the original build run.`);
          }
          if (existing) remove(existing);
          send(path);
          return;
        }

        // Upload before removing the live name. Keep the previous copy until
        // the replacement is in place so a failed swap can restore or resume.
        if (!staged || !(await matches(staged))) {
          if (staged) remove(staged);
          await Bun.write(`${path}.pending`, Bun.file(path));
          send(`${path}.pending`);
          continue;
        }
        if (existing && backup) remove(backup);
        const prior = existing ? rename(existing, `${name}.previous`) : backup;
        try {
          rename(staged, name);
        } catch (error) {
          // A timeout can occur after the server changed the name.
          if (prior && !assets().some((asset) => asset.name === name)) rename(prior, name);
          throw error;
        }
        if (prior) remove(prior);
        return;
      } catch (error) {
        if (attempt === 3) throw error;
        await Bun.sleep(5_000 * attempt);
      }
    }
  }

  for (const name of files) await upload(release, join(bundleDir, name));
  // A new latest release must already contain all working feeds when it goes public.
  let body = addDownloads(release.body ?? "", repo, platform, version);
  if (newLatest) {
    for (const other of platformNames.filter((name) => name !== platform)) {
      for (const name of platforms[other].pointers) {
        const path = await pullPointer(name);
        if (path) {
          await upload(release, path, true);
          if (name === platforms[other].pointers.at(-1)) {
            body = addDownloads(body, repo, other, pointerVersion(other, await Bun.file(path).text()));
          }
        }
      }
    }
  }
  if (release.draft || release.id !== latest?.id || useIncoming) {
    for (const name of pointers) await upload(release, join(bundleDir, name), true);
  }

  if (release.draft || newLatest || body !== release.body) {
    api(`releases/${release.id}`, release.draft
      ? { body, draft: false, make_latest: newLatest ? "true" : "false" }
      : { body, ...(newLatest ? { make_latest: "true" } : {}) }, "PATCH");
  }
  // A late platform can advance its pointers on a newer GitHub release, but
  // its enclosure URLs continue to address the tag that holds its packages.
  if (advance && !newLatest && latest && latest.id !== release.id) {
    for (const name of pointers) await upload(latest, join(bundleDir, name), true);
    const liveBody = addDownloads(latest.body ?? "", repo, platform, version);
    if (liveBody !== latest.body) api(`releases/${latest.id}`, { body: liveBody }, "PATCH");
  }
}

if (import.meta.main) {
  const [runId, platform] = process.argv.slice(2);
  if (!runId || !/^\d+$/.test(runId) || !platformNames.includes(platform as Platform)) {
    throw new Error("Usage: publish-release.ts <build run ID> <macos|linux|windows>");
  }
  await publish(runId, platform as Platform);
}
