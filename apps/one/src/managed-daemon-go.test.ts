import { expect, test } from 'bun:test'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { mkdtemp, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { WakuClient } from '@waku/client'
import { createDaemonConnection } from './daemon-connection'
import { createManagedDaemon, type ManagedDaemonHost } from './managed-daemon'
import { addProject } from './projects'
import { activateNewTask, newTask, prepareNewTask } from './new-task'

const executable = process.env.GODDARD_GO_FIXTURE_BINARY
const migrations = resolve(import.meta.dir, '../../../db/migrations')
const token = 'desktop-fixture-token'

test.skipIf(!executable)('desktop client persists a project and prepared task across Go fixture reconnect and restart', async () => {
  const root = await mkdtemp(join(tmpdir(), 'goddard-one-go-'))
  await writeFile(join(root, '.goddard-go-fixture'), 'fixture', { mode: 0o600 })
  let launches = 0
  let connected = 0
  let notifyConnected: (() => void) | undefined
  const host: ManagedDaemonHost = {
    loadSettings: async () => ({ token, allowedOrigins: ['https://desktop.example'] }),
    async spawn({ token, allowedOrigins, onStdout, onExit }) {
      launches++
      const child = spawn(executable!, [
        '--fixture-dir', root, '--migration-dir', migrations, '--default-cwd', root,
        '--bind', '127.0.0.1:0', '--parent-pid', String(process.pid),
        '--partial-provider-probe',
        ...allowedOrigins.flatMap((origin) => ['--allow-origin', origin]),
      ], {
        env: { HOME: root, PATH: process.env.PATH, GODDARD_DAEMON_TOKEN: token },
        stdio: ['ignore', 'pipe', 'pipe'],
      })
      child.stdout.setEncoding('utf8')
      child.stdout.on('data', onStdout)
      child.stderr.resume()
      child.once('exit', onExit)
      await once(child, 'spawn')
      const alive = () => child.exitCode === null && child.signalCode === null
      return {
        pid: child.pid!,
        isAlive: alive,
        async terminate() {
          if (!alive()) return
          const exited = once(child, 'exit')
          child.kill('SIGTERM')
          let timeout: ReturnType<typeof setTimeout> | undefined
          try {
            await Promise.race([
              exited,
              new Promise<never>((_, reject) => { timeout = setTimeout(() => reject(new Error('fixture did not exit')), 5000) }),
            ])
          } catch (error) {
            if (alive()) { child.kill('SIGKILL'); await exited }
            throw error
          } finally {
            if (timeout !== undefined) clearTimeout(timeout)
          }
        },
      }
    },
  }
  const managed = createManagedDaemon(host)
  let restarted: ReturnType<typeof createManagedDaemon> | undefined
  let restartedClient: WakuClient | undefined
  let connection: ReturnType<typeof createDaemonConnection> | undefined
  const waitConnected = () => new Promise<void>((resolve, reject) => {
    const timeout = setTimeout(() => reject(new Error('desktop client did not connect')), 5000)
    notifyConnected = () => { clearTimeout(timeout); resolve() }
  })
  try {
    const endpoint = await managed.start()
    expect((await managed.start()).address).toBe(endpoint.address)
    expect(launches).toBe(1)
    const client = new WakuClient({ address: endpoint.address, token: endpoint.token, requestTimeoutMs: 5000 })
    connection = createDaemonConnection(client, {
      onStatus: () => {},
      onConnected: () => { connected++; notifyConnected?.() },
      onDisconnected: () => {},
      retryDelay: () => 0,
    })
    const initial = waitConnected()
    connection.start()
    await initial
    const first = await client.request({ type: 'loadTaskState' })
    expect(first.type).toBe('taskState')
    if (first.type === 'taskState') expect(first.sessions).toEqual([])
    const probe = await client.request({
      type: 'probeProvider', provider: 'codex', binaryOverride: executable!,
      discoverModels: false, probeVersion: false,
    })
    expect(probe.type).toBe('providerProbe')
    if (probe.type === 'providerProbe') {
      expect(probe.probe.installed).toBe(true)
      expect(probe.probe.path).toBe(executable)
      expect(probe.probe.models[0]?.id).toBe('gpt-5.6-sol')
      expect(probe.version).toBeNull()
    }
    const project = await addProject(client, root)
    const prepared = prepareNewTask(newTask(project.id), 'A persisted desktop prompt')
    await activateNewTask(client, prepared)
    const hydrated = await client.request({ type: 'hydrateSession', sessionId: prepared.task.id })
    expect(hydrated.type).toBe('session')
    if (hydrated.type === 'session') {
      expect(hydrated.session?.messages[0]?.content).toBe('A persisted desktop prompt')
      expect(hydrated.session?.turns[0]?.id).toBe(prepared.turnId)
    }
    const reconnected = waitConnected()
    client.disconnect()
    await reconnected
    expect(connected).toBe(2)
    expect(launches).toBe(1)
    const afterReconnect = await client.request({ type: 'loadTaskState' })
    expect(afterReconnect.type).toBe('taskState')
    if (afterReconnect.type === 'taskState') expect(afterReconnect.projects.map((item) => item.id)).toContain(project.id)
    if (afterReconnect.type === 'taskState') expect(afterReconnect.sessions.map((item) => item.id)).toContain(prepared.task.id)
    connection.stop()
    connection = undefined
    await managed.stop()
    restarted = createManagedDaemon(host)
    const next = await restarted.start()
    expect(launches).toBe(2)
    restartedClient = new WakuClient({ address: next.address, token: next.token, requestTimeoutMs: 5000 })
    await restartedClient.connect()
    const afterRestart = await restartedClient.request({ type: 'loadTaskState' })
    expect(afterRestart.type).toBe('taskState')
    if (afterRestart.type === 'taskState') expect(afterRestart.projects.map((item) => item.id)).toContain(project.id)
    if (afterRestart.type === 'taskState') expect(afterRestart.sessions.map((item) => item.id)).toContain(prepared.task.id)
    const restored = await restartedClient.request({ type: 'hydrateSession', sessionId: prepared.task.id })
    expect(restored.type).toBe('session')
    if (restored.type === 'session') {
      expect(restored.session?.messages[0]?.content).toBe('A persisted desktop prompt')
      expect(restored.session?.turns[0]?.id).toBe(prepared.turnId)
    }
  } finally {
    restartedClient?.disconnect()
    connection?.stop()
    await restarted?.stop()
    await managed.stop()
    await rm(root, { recursive: true, force: true })
  }
  expect(managed.status).toBe('stopped')
}, 20000)
