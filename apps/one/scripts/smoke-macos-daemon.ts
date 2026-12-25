import { mkdtemp, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { WakuClient } from '@waku/client'
import { createManagedDaemon } from '../src/managed-daemon'
import { managedDaemonEnvironment } from '../src/managed-daemon-environment'

if (process.platform !== 'darwin') throw new Error('The bundle smoke test requires macOS.')
const data = await mkdtemp(join(tmpdir(), 'goddard-one-smoke-'))
const executable = fileURLToPath(
  new URL('../.one/native/macos/Goddard.app/Contents/MacOS/One', import.meta.url),
)
const token = crypto.randomUUID()
let client: WakuClient | undefined
let child: ReturnType<typeof spawnDaemon> | undefined

function spawnDaemon() {
  return Bun.spawn([
    join(dirname(executable), 'goddard-daemon'),
    '--bind', '127.0.0.1:0',
    '--parent-pid', String(process.pid),
  ], {
    env: managedDaemonEnvironment({
      PATH: process.env.PATH ?? '/usr/bin:/bin',
      HOME: data,
      GODDARD_DEV_DATA_DIR: data,
    }, token, executable),
    stdin: 'ignore',
    stdout: 'pipe',
    stderr: 'ignore',
  })
}

const daemon = createManagedDaemon({
  async loadSettings() {
    return { token, allowedOrigins: [] }
  },
  async spawn({ onStdout, onExit }) {
    const process = spawnDaemon()
    child = process
    void process.exited.then(onExit)
    void (async () => {
      const decoder = new TextDecoder()
      for await (const chunk of process.stdout) onStdout(decoder.decode(chunk, { stream: true }))
    })().catch(() => {})
    return {
      pid: process.pid,
      isAlive: () => process.exitCode === null && process.signalCode === null,
      async terminate() {
        process.kill()
        const deadline = Date.now() + 1000
        while (process.exitCode === null && process.signalCode === null && Date.now() < deadline)
          await Bun.sleep(25)
        if (process.exitCode === null && process.signalCode === null)
          throw new Error('The bundled daemon did not stop.')
      },
    }
  },
}, 15_000)

try {
  const endpoint = await daemon.start()
  client = new WakuClient({ address: endpoint.address, token })
  await client.connect()
  const catalog = await client.request({ type: 'loadTaskState' }, undefined, undefined, { timeoutMs: 5000 })
  if (catalog.type !== 'taskState' || catalog.sessions.length)
    throw new Error('The bundled daemon did not return a fresh workspace.')
  client.disconnect()
  await daemon.stop()
  console.log('Bundled daemon started, authenticated, loaded a fresh workspace, and stopped.')
} finally {
  client?.disconnect()
  if (child && child.exitCode === null && child.signalCode === null) {
    child.kill('SIGKILL')
    await child.exited
  }
  await rm(data, { recursive: true, force: true })
}
