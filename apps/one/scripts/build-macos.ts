import { spawnSync } from 'node:child_process'
import { chmodSync, copyFileSync, existsSync, mkdirSync } from 'node:fs'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { daemonBuildProfile } from './daemon-build-profile'
import { writeSshResource } from './ssh-resource'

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
const daemon = join(targetDirectory, profile.directory, 'goddard-daemon')
const agent = join(targetDirectory, profile.directory, 'goddard-agent')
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
  ...profile.cargoArgs,
])
for (const executable of [daemon, agent]) {
  if (!existsSync(executable)) throw new Error(`Cargo did not produce ${executable}`)
}

const identity = process.env.GODDARD_ONE_CODESIGN_IDENTITY || '-'
run(
  'bun',
  ['scripts/one.ts', 'build', '--target', 'macos', '--signing-identity', identity],
  appDirectory,
)
const bundle = join(appDirectory, '.one/native/macos/Goddard.app')
writeSshResource(repository, join(bundle, 'Contents/Resources/ssh'))
const terminalResources = join(bundle, 'Contents/Resources/terminal')
mkdirSync(terminalResources, { recursive: true })
copyFileSync(
  join(repository, 'temp/one-terminal/index.html'),
  join(terminalResources, 'index.html'),
)
const bundledDaemon = join(bundle, 'Contents/MacOS/goddard-daemon')
const bundledAgent = join(bundle, 'Contents/Resources/goddard-agent')
copyFileSync(daemon, bundledDaemon)
copyFileSync(agent, bundledAgent)
chmodSync(bundledDaemon, 0o755)
chmodSync(bundledAgent, 0o755)
const signingFlags = ['--force', '--sign', identity]
if (identity !== '-') signingFlags.push('--options', 'runtime', '--timestamp')
run('codesign', [...signingFlags, '--identifier', 'ai.goddard.desktop.daemon', bundledDaemon])
run('codesign', [...signingFlags, '--identifier', 'ai.goddard.desktop.agent', bundledAgent])
// One supplies the app entitlements during its initial signature.
run('codesign', [...signingFlags, '--preserve-metadata=entitlements,requirements,flags', bundle])
