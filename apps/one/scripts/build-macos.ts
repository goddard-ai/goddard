import { spawnSync } from 'node:child_process'
import { copyFileSync, mkdirSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { homedir } from 'node:os'
import { fileURLToPath } from 'node:url'
import { previewLinkScheme } from '../src/desktop-deep-link'
import { daemonBuildProfile } from './daemon-build-profile'
import { writeSshResource } from './ssh-resource'
import { writeWireframeResource } from './wireframe-resource'
import { bundleExecutables, bundleSandboxRunner } from './bundle-executables'

const appDirectory = fileURLToPath(new URL('../', import.meta.url))
const repository = fileURLToPath(new URL('../../../', import.meta.url))

function run(command: string, args: string[], cwd = repository) {
  const result = spawnSync(command, args, { cwd, stdio: 'inherit' })
  if (result.error) throw result.error
  if (result.status !== 0) throw new Error(`${command} failed (${result.status ?? 'terminated'})`)
}

if (process.platform !== 'darwin') throw new Error('The One macOS build requires macOS.')
const profile = daemonBuildProfile(process.argv.slice(2))

// Cargo metadata honors CARGO_TARGET_DIR and workspace configuration.
const metadata = spawnSync('cargo', ['metadata', '--format-version', '1', '--no-deps'], {
  cwd: repository,
  encoding: 'utf8',
})
if (metadata.error || metadata.status !== 0)
  throw new Error(
    `Could not determine the Cargo target directory: ${metadata.error?.message ?? metadata.stderr}`,
  )
const targetDirectory = (JSON.parse(metadata.stdout) as { target_directory: string })
  .target_directory
const cargo = Bun.which('mbx') ?? 'cargo'
run(cargo, [
  'build',
  '--package',
  'waku-daemon',
  '--bin',
  'goddard-daemon',
  '--package',
  'waku-agent',
  '--bin',
  'goddard-agent',
  '--package',
  'waku-runtime-host',
  '--bin',
  'waku-runtime-host',
  ...profile.cargoArgs,
])

const identity = process.env.GODDARD_ONE_CODESIGN_IDENTITY || '-'
run(
  'bun',
  ['scripts/one.ts', 'build', '--target', 'macos', '--signing-identity', identity],
  appDirectory,
)
const bundle = join(appDirectory, '.one/native/macos/Goddard.app')
// Desktop links are commands for the workspace, so keep them out of One's route table.
run('/usr/bin/plutil', [
  '-insert', 'CFBundleURLTypes', '-json',
  JSON.stringify([{ CFBundleURLName: 'Goddard Preview', CFBundleURLSchemes: [previewLinkScheme] }]),
  join(bundle, 'Contents/Info.plist'),
])
// A relocated debug daemon would otherwise default to the checkout path
// embedded at compile time. Give the app the profile before signing.
writeFileSync(join(bundle, 'Contents/Resources/goddard-daemon-profile'), profile.directory)
writeWireframeResource(repository, join(bundle, 'Contents/Resources/wireframe'))
writeSshResource(repository, join(bundle, 'Contents/Resources/ssh'))
const terminalResources = join(bundle, 'Contents/Resources/terminal')
mkdirSync(terminalResources, { recursive: true })
copyFileSync(
  join(repository, 'temp/one-terminal/index.html'),
  join(terminalResources, 'index.html'),
)
const [bundledDaemon, bundledAgent, bundledRuntimeHost] = bundleExecutables(
  targetDirectory, profile.directory, bundle,
)
let bundledSandbox: string | null = null
if (profile.directory === 'release') {
  const source = process.env.GODDARD_SHURU_BIN || join(homedir(), '.local/bin/shuru')
  bundledSandbox = bundleSandboxRunner(source, bundle)
  if (!bundledSandbox)
    console.warn(`No sandbox runner at ${source}; sandboxed tasks will need a local installation.`)
}
const signingFlags = ['--force', '--sign', identity]
if (identity !== '-') signingFlags.push('--options', 'runtime', '--timestamp')
run('codesign', [...signingFlags, '--identifier', 'ai.goddard.desktop.daemon', bundledDaemon])
run('codesign', [...signingFlags, '--identifier', 'ai.goddard.desktop.agent', bundledAgent])
run('codesign', [...signingFlags, '--identifier', 'ai.goddard.desktop.runtime-host', bundledRuntimeHost])
if (bundledSandbox && identity !== '-')
  run('codesign', [
    ...signingFlags,
    '--entitlements', join(repository, 'scripts/shuru.entitlements'),
    '--identifier', 'ai.goddard.desktop.shuru', bundledSandbox,
  ])
// One supplies the app entitlements during its initial signature.
run('codesign', [...signingFlags, '--preserve-metadata=entitlements,requirements,flags', bundle])
// Helpers in Resources are sealed by the outer signature as resources.
// Verify their executable signatures independently as well.
for (const helper of [bundledDaemon, bundledAgent, bundledRuntimeHost]) {
  run('codesign', ['--verify', '--strict', helper])
}
if (bundledSandbox && identity !== '-') run('codesign', ['--verify', '--strict', bundledSandbox])
run('codesign', ['--verify', '--deep', '--strict', bundle])
