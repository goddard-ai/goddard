import { buildTrackpad } from './trackpad'
import { spawnSync } from 'node:child_process'
import { existsSync, readFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { writeSshResource } from './ssh-resource'
import { writeWireframeResource } from './wireframe-resource'

const appDirectory = fileURLToPath(new URL('../', import.meta.url))
const appPackage = JSON.parse(readFileSync(join(appDirectory, 'package.json'), 'utf8')) as {
  dependencies?: { one?: string }
}
const requiredVersion = appPackage.dependencies?.one
if (!requiredVersion) {
  console.error('apps/one/package.json must declare the One framework version.')
  process.exit(1)
}

const localPrefix = join(appDirectory, '.one-cli')
const cliPrefix =
  process.env.ONE_CLI_PREFIX ??
  (existsSync(join(localPrefix, 'bin', 'one')) ? localPrefix : undefined)
const env = cliPrefix ? { ...process.env, ONE_CLI_PREFIX: cliPrefix } : process.env
const cli = cliPrefix ? resolve(cliPrefix, 'bin', 'one') : 'one'
const versionResult = spawnSync(cli, ['version'], { encoding: 'utf8', env })
const installedVersion = versionResult.stdout?.trim()

if (
  versionResult.error ||
  versionResult.status !== 0 ||
  installedVersion !== `one v${requiredVersion}`
) {
  console.error(
    `One CLI ${requiredVersion} is required; found ${installedVersion || versionResult.error?.message || 'no version output'}.`,
  )
  console.error('Install the pinned CLI by following apps/one/README.md.')
  process.exit(1)
}

const [command, ...args] = process.argv.slice(2)
if (!command) {
  console.error('Usage: bun apps/one/scripts/one.ts <one-command> [options]')
  process.exit(1)
}

const runtimeEnv =
  command === 'dev'
    ? {
        ...env,
        GODDARD_ONE_TRACKPAD: process.platform === 'darwin'
          ? buildTrackpad(join(appDirectory, '.one/dev'), ['--force', '--sign', '-']) : undefined,
        GODDARD_ONE_TERMINAL_ASSETS: fileURLToPath(
          new URL('../../../temp/one-terminal', import.meta.url),
        ),
        GODDARD_ONE_WIREFRAME_ASSETS: fileURLToPath(
          new URL('../../../temp/one-wireframe', import.meta.url),
        ),
        GODDARD_ONE_SSH_ASSETS: fileURLToPath(new URL('../../../temp/one-ssh', import.meta.url)),
      }
    : env
if (command === 'dev') {
  writeWireframeResource(
    fileURLToPath(new URL('../../../', import.meta.url)),
    runtimeEnv.GODDARD_ONE_WIREFRAME_ASSETS!,
  )
  const version = writeSshResource(
    fileURLToPath(new URL('../../../', import.meta.url)),
    runtimeEnv.GODDARD_ONE_SSH_ASSETS!,
  )
  const commit = spawnSync('git', ['rev-parse', 'HEAD'], {
    cwd: appDirectory,
    encoding: 'utf8',
  }).stdout?.trim()
  Object.assign(runtimeEnv, {
    GODDARD_ONE_DEBUG_VERSION: version,
    GODDARD_ONE_DEBUG_COMMIT: commit ?? '',
  })
}
const result = spawnSync(cli, [command, ...args], { stdio: 'inherit', env: runtimeEnv })
if (result.error) {
  console.error(result.error.message)
  process.exitCode = 1
} else {
  process.exitCode = result.status ?? 1
}
