import { mkdtemp, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { loadComposerDrafts, WakuClient, type Project } from '@waku/client'
import { saveTaskDraft } from '../src/composer-drafts'
import { createManagedDaemon } from '../src/managed-daemon'
import { managedDaemonEnvironment } from '../src/managed-daemon-environment'
import { newTask, prepareNewTask } from '../src/new-task'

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

const makeDaemon = () => createManagedDaemon({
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

async function connect(daemon: ReturnType<typeof makeDaemon>) {
  const endpoint = await daemon.start()
  client = new WakuClient({ address: endpoint.address, token })
  await client.connect()
  return client
}

try {
  const daemon = makeDaemon()
  const first = await connect(daemon)
  const catalog = await first.request({ type: 'loadTaskState' }, undefined, undefined, { timeoutMs: 5000 })
  if (catalog.type !== 'taskState' || catalog.sessions.length)
    throw new Error('The bundled daemon did not return a fresh workspace.')
  const project: Project = {
    id: crypto.randomUUID(),
    name: 'Smoke workspace',
    path: data,
    created_at: Math.floor(Date.now() / 1000),
    temporary: false,
    starred: false,
    submissions_enabled: false,
  }
  const { task, messageId } = prepareNewTask(newTask(project.id), 'Smoke test message')
  task.status = 'idle'
  task.turns = task.turns.map((turn) => ({
    ...turn, status: 'completed', completed_at: project.created_at,
  }))
  const saved = await first.request({
    type: 'saveTaskState',
    projects: [...catalog.projects, project],
    liveSessionIds: [task.id],
    sessions: [task],
    sessionTails: [],
  })
  if (saved.type !== 'taskStateSaved' || !saved.sessions.some((entry) => entry.id === task.id))
    throw new Error('The bundled daemon did not save the test task.')
  await saveTaskDraft(first, task, { text: 'Smoke test draft' })
  first.disconnect()
  await daemon.stop()
  const restarted = makeDaemon()
  const second = await connect(restarted)
  const restored = await second.request({ type: 'loadTaskState' })
  const hydrated = await second.request({ type: 'hydrateSession', sessionId: task.id })
  const drafts = await loadComposerDrafts(second)
  if (
    restored.type !== 'taskState' ||
    !restored.projects.some((entry) => entry.id === project.id && entry.path === project.path) ||
    !restored.sessions.some((entry) => entry.id === task.id && entry.project_id === project.id) ||
    hydrated.type !== 'session' ||
    !hydrated.session?.messages.some(
      (message) => message.id === messageId && message.content === 'Smoke test message',
    ) ||
    drafts.sessions?.[task.id]?.text !== 'Smoke test draft'
  ) throw new Error('The bundled daemon did not restore the project, task, transcript, and draft.')
  second.disconnect()
  await restarted.stop()
  console.log('Bundled daemon started, authenticated, and restored the workspace after restart.')
} finally {
  client?.disconnect()
  if (child && child.exitCode === null && child.signalCode === null) {
    child.kill('SIGKILL')
    await child.exited
  }
  await rm(data, { recursive: true, force: true })
}
