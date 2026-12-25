import { existsSync } from 'node:fs'
import { mkdtemp, readFile, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const output = process.argv[2]
if (process.platform !== 'darwin' || !output)
  throw new Error('Usage on macOS: bun apps/one/scripts/smoke-macos-preview.ts <preview.zip>')

const archive = resolve(output)
if (existsSync(archive)) throw new Error('Choose a new preview archive path.')

const bundle = fileURLToPath(new URL('../.one/native/macos/Goddard.app', import.meta.url))
const fixture = await mkdtemp(join(tmpdir(), 'goddard-one-preview-'))
const unpacked = join(fixture, 'Relocated Preview')
const app = join(unpacked, 'Goddard.app')

async function run(executable: string, ...args: string[]) {
  const child = Bun.spawn([executable, ...args], { stdout: 'inherit', stderr: 'inherit' })
  if (await child.exited) throw new Error(`Preview check failed: ${executable}`)
}

try {
  await run('/usr/bin/ditto', '-c', '-k', '--keepParent', bundle, archive)
  await run('/usr/bin/ditto', '-x', '-k', archive, unpacked)
  if (await readFile(join(app, 'Contents/Resources/goddard-daemon-profile'), 'utf8') !== 'debug')
    throw new Error('Expected a debug daemon in the preview.')
  await run('/usr/bin/codesign', '--verify', '--deep', '--strict', app)
  for (const executable of ['MacOS/goddard-daemon', 'MacOS/waku-runtime-host', 'Resources/goddard-agent'])
    await run('/usr/bin/codesign', '--verify', '--strict', join(app, 'Contents', executable))
  const agent = Bun.spawnSync([join(app, 'Contents/Resources/goddard-agent'), '--help'], {
    env: { HOME: fixture, PATH: '/usr/bin:/bin' },
  })
  if (agent.exitCode !== 0 || !agent.stdout.toString().includes('goddard-agent'))
    throw new Error('The relocated agent did not return its CLI help.')
  const terminal = await readFile(join(app, 'Contents/Resources/terminal/index.html'), 'utf8')
  if (!terminal.includes('terminalWrite') || !terminal.includes('terminalRestore'))
    throw new Error('The relocated preview is missing its terminal renderer.')
  const bootstrapPath = join(app, 'Contents/Resources/ssh/bootstrap.json')
  const bootstrap = JSON.parse(await readFile(bootstrapPath, 'utf8'))
  if (!bootstrap.version || typeof bootstrap.script !== 'string' ||
      !bootstrap.script.includes('%VERSION%') || !bootstrap.script.includes('%PROTOCOL%'))
    throw new Error('The relocated preview is missing its SSH bootstrap.')
  await run(process.execPath, fileURLToPath(new URL('smoke-macos-daemon.ts', import.meta.url)), app)
} finally {
  await rm(fixture, { recursive: true, force: true })
}
