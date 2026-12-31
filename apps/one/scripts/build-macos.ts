import { buildTrackpad } from './trackpad'
import { fontResources } from './bundled-fonts'
import { previewSwiftLibrary } from './preview-executables'
import { previewVersion } from './preview-version'
import { execFileSync, spawnSync } from 'node:child_process'
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { homedir, tmpdir } from 'node:os'
import { fileURLToPath } from 'node:url'
import { writeCuaSkill } from '../../../scripts/cua-api'
import { previewLinkScheme } from '../src/desktop-deep-link'
import { previewBuildOptions } from './daemon-build-profile'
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
const { profile, bundle, oneArgs } = previewBuildOptions(process.argv.slice(2), appDirectory)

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
// Build the shared REPL separately so the GPUI package's Cargo features
// do not change the daemon, agent or runtime host.
run(cargo, ['build', '--package', 'goddard-phonon', ...profile.cargoArgs])
run(cargo, ['build', '--package', 'waku', '--bin', 'goddard_js_repl', ...profile.cargoArgs])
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
  ['scripts/one.ts', 'build', '--target', 'macos', '--signing-identity', identity, ...oneArgs],
  appDirectory,
)
run('/usr/bin/plutil', [
  '-replace', 'NSMicrophoneUsageDescription', '-string',
  'Goddard records speech when you start composer dictation and transcribes it locally on this Mac.',
  join(bundle, 'Contents/Info.plist'),
])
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
const version = writeSshResource(repository, join(bundle, 'Contents/Resources/ssh'))
const fields = previewVersion(version, process.env.GODDARD_BUILD_NUMBER)
for (const [key, value] of Object.entries({ ...fields, ATSApplicationFontsPath: 'fonts' })) {
  run('/usr/bin/plutil', ['-replace', key, '-string', value, join(bundle, 'Contents/Info.plist')])
}
// Replace One's generated icon before the final signature, as in scripts/bundle.sh.
copyFileSync(
  join(repository, 'resources', profile.directory === 'debug' ? 'AppIconDev.icns' : 'AppIcon.icns'),
  join(bundle, 'Contents/Resources/AppIcon.icns'),
)
const fonts = join(bundle, 'Contents/Resources/fonts')
mkdirSync(fonts, { recursive: true })
for (const file of fontResources) {
  copyFileSync(join(repository, 'assets/fonts', file), join(fonts, file))
}
const terminalResources = join(bundle, 'Contents/Resources/terminal')
mkdirSync(terminalResources, { recursive: true })
copyFileSync(
  join(repository, 'temp/one-terminal/index.html'),
  join(terminalResources, 'index.html'),
)
const { daemon, agent, host, repl, phonon } = bundleExecutables(
  targetDirectory, profile.directory, bundle,
)
// The daemon derives the helper name from GODDARD_APP_EXECUTABLE, not the
// display name of the outer bundle. Keep the preview's permission identity separate.
function bundleField(key: string) {
  return execFileSync('/usr/bin/plutil', [
    '-extract', key, 'raw', '-o', '-', join(bundle, 'Contents/Info.plist'),
  ], { encoding: 'utf8' }).trim()
}
const helperName = bundleField('CFBundleExecutable') + ' Computer Use'
const cachedHelper = execFileSync('/bin/sh', [
  'scripts/prepare-computer-use.sh', profile.directory, targetDirectory,
  helperName, bundleField('CFBundleIdentifier'), identity,
], { cwd: repository, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] }).trim()
const computerHelper = join(bundle, 'Contents/Helpers', helperName + '.app')
run('/usr/bin/ditto', [cachedHelper, computerHelper])
run('codesign', ['--verify', '--deep', '--strict', computerHelper])
await writeCuaSkill(
  join(computerHelper, 'Contents/MacOS', helperName),
  join(bundle, 'Contents/Resources/skills/goddard-computer-use/SKILL.md'),
)
let bundledSandbox: string | null = null
if (profile.directory === 'release') {
  const source = process.env.GODDARD_SHURU_BIN || join(homedir(), '.local/bin/shuru')
  bundledSandbox = bundleSandboxRunner(source, bundle)
  if (!bundledSandbox)
    console.warn(`No sandbox runner at ${source}; sandboxed tasks will need a local installation.`)
}
const signingFlags = ['--force', '--sign', identity]
if (identity !== '-') {
  signingFlags.push('--options', 'runtime', '--timestamp')
  run('codesign', [...signingFlags, join(bundle, 'Contents', previewSwiftLibrary)])
}
buildTrackpad(join(bundle, 'Contents/PlugIns'), signingFlags)
run('codesign', [...signingFlags, '--identifier', 'ai.goddard.desktop.daemon', daemon])
run('codesign', [...signingFlags, '--identifier', 'ai.goddard.desktop.agent', agent])
run('codesign', [...signingFlags, '--identifier', 'ai.goddard.desktop.runtime-host', host])
run('codesign', [...signingFlags, '--identifier', 'ai.goddard.desktop.js-repl', repl])
run('codesign', [...signingFlags, '--identifier', 'ai.goddard.desktop.phonon', phonon])
if (bundledSandbox && identity !== '-')
  run('codesign', [
    ...signingFlags,
    '--entitlements', join(repository, 'scripts/shuru.entitlements'),
    '--identifier', 'ai.goddard.desktop.shuru', bundledSandbox,
  ])
// Keep One's existing grants. Only the foreground client records dictation.
const signing = mkdtempSync(join(tmpdir(), 'one-signing-'))
try {
  const entitlements = join(signing, 'app.entitlements')
  writeFileSync(entitlements, execFileSync('/usr/bin/codesign',
    ['--display', '--entitlements', '-', '--xml', bundle], { stdio: ['ignore', 'pipe', 'inherit'] }))
  run('/usr/bin/plutil', ['-replace', 'com\\.apple\\.security\\.device\\.audio-input', '-bool', 'YES', entitlements])
  run('codesign', [...signingFlags, '--preserve-metadata=requirements,flags', '--entitlements', entitlements, bundle])
} finally {
  rmSync(signing, { recursive: true, force: true })
}
// Helpers in Resources are sealed by the outer signature as resources.
// Verify their executable signatures independently as well.
for (const helper of [daemon, agent, host, repl, phonon]) {
  run('codesign', ['--verify', '--strict', helper])
}
if (bundledSandbox && identity !== '-') run('codesign', ['--verify', '--strict', bundledSandbox])
run('codesign', ['--verify', '--deep', '--strict', bundle])
