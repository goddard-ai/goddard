import { gitRoot } from './git-file-content'
import type { AgentSession, LandOutcome, Project, WakuClient } from '@waku/client'

type Landed = Extract<LandOutcome, { landed: unknown }>['landed']
type Owner = {
  daemon: string
  taskId: string
  cwd: string
  historyGeneration: number
  incognito: boolean
}

export type LandingCatalog = {
  projects: readonly Pick<Project, 'id' | 'path' | 'kind'>[]
  sessions: readonly Pick<
    AgentSession,
    'id' | 'project_id' | 'workspace' | 'incognito' | 'history_generation'
  >[]
}
type Recipient = { taskId: string; generation: number; receiptId: string }
const uuid = /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i

function linkedTasks(owner: Owner, catalog: LandingCatalog) {
  const projects = new Set(
    catalog.projects
      .filter((project) => project.path === owner.cwd && project.kind !== 'friends')
      .map((project) => project.id),
  )
  return catalog.sessions.filter((task) => {
    if (task.id === owner.taskId || task.incognito) return false
    const workspace = task.workspace
    return workspace?.kind === 'worktree'
      ? workspace.path === owner.cwd && !workspace.adoptedBy
      : workspace?.kind === 'local' && projects.has(task.project_id)
  })
}

const saving = new WeakMap<WakuClient, Map<string, Promise<void>>>()

/** Local acknowledgements keep their existing key; remote ones follow the transport. */
export function landingAcknowledgementKey(
  daemon: string,
  cwd: string,
  jobId: string,
  remoteScope?: string,
) {
  return (
    'goddard.one.landing-ack:' +
    JSON.stringify(remoteScope ? [daemon, cwd, jobId, remoteScope] : [daemon, cwd, jobId])
  )
}

// Store identifiers and history generations only. The daemon owns the landing result.
export function landingReceipts(owner: Owner, storage: Storage | null) {
  const { daemon, taskId, cwd, historyGeneration, incognito } = owner
  const scope = 'goddard.one.landing-receipt.v1:' + JSON.stringify([daemon, taskId, cwd])
  const journal = incognito ? null : storage
  const live = new Map<string, Recipient[]>()
  function read() {
    const raw = journal?.getItem(scope)
    const entries = new Map<string, { generation: number; linked: Recipient[] }>()
    if (!raw) return entries
    const parsed: unknown = JSON.parse(raw)
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed))
      throw new Error('Invalid landing record.')
    for (const [id, generation] of Object.entries(parsed)) {
      if (!uuid.test(id) || !Number.isSafeInteger(generation)) continue
      const targets = (parsed as Record<string, unknown>)['linked:' + id]
      const linked = Array.isArray(targets)
        ? targets.filter(
            (row) =>
              row &&
              typeof row.taskId === 'string' &&
              Number.isSafeInteger(row.generation) &&
              typeof row.receiptId === 'string' &&
              uuid.test(row.receiptId),
          )
        : []
      entries.set(id, { generation, linked })
    }
    return entries
  }
  function write(entries: ReturnType<typeof read>) {
    if (!entries.size) return journal?.removeItem(scope)
    // Keep v1 job-to-generation entries readable by clients without linked notices.
    const data: Record<string, number | Recipient[]> = {}
    for (const [id, { generation, linked }] of entries) {
      data[id] = generation
      if (linked.length) data['linked:' + id] = linked
    }
    journal?.setItem(scope, JSON.stringify(data))
  }
  function remember(id: string, catalog?: LandingCatalog) {
    if (incognito) return
    const linked = catalog
      ? linkedTasks(owner, catalog).map((task) => ({
          taskId: task.id,
          generation: task.history_generation ?? 0,
          receiptId: crypto.randomUUID(),
        }))
      : []
    live.set(id, linked)
    if (!journal) throw new Error('Landing recovery storage unavailable.')
    const entries = read()
    entries.set(id, { generation: historyGeneration, linked })
    write(entries)
  }
  function forget(id: string, expected = historyGeneration) {
    live.delete(id)
    if (!journal) return
    const entries = read()
    if (entries.get(id)?.generation !== expected) return
    entries.delete(id)
    write(entries)
  }
  async function send(client: WakuClient, id: string, landed: Landed, current: () => boolean) {
    const receipt = {
      id,
      turn_id: null,
      role: 'system' as const,
      content: 'Landed on ' + landed.base,
      notice: {
        type: 'landed' as const,
        base: landed.base,
        commits: landed.commits,
        ahead: landed.ahead,
      },
      created_at: Math.floor(Date.now() / 1000),
      streaming: false,
    }
    const response = await client.request(
      { type: 'saveLandingReceipt', historyGeneration, receipt, settled: false },
      taskId,
    )
    if (response.type !== 'ack')
      throw new Error('The daemon did not acknowledge the landing notice.')
    const linked = live.get(id) ?? read().get(id)?.linked
    if (linked?.length) {
      // Never expand the admission snapshot on replay. A new or rewound chat
      // on this path must not inherit an earlier landing.
      if (!current()) return
      const catalog = await client.request({ type: 'loadTaskState' })
      if (!current()) return
      if (catalog.type !== 'taskState') throw new Error('Could not verify related landing tasks.')
      const tasks = new Map(
        linkedTasks(owner, catalog).map((task) => [task.id, task.history_generation ?? 0]),
      )
      for (const target of linked) {
        if (!current()) return
        if (tasks.get(target.taskId) !== target.generation) continue
        const response = await client.request(
          {
            type: 'saveLandingReceipt',
            historyGeneration: target.generation,
            receipt: { ...receipt, id: target.receiptId },
            settled: false,
          },
          target.taskId,
        )
        if (response.type !== 'ack')
          throw new Error('The daemon did not acknowledge a related landing notice.')
      }
    }
    forget(id)
  }
  function save(client: WakuClient, id: string, landed: Landed, current = () => client.connected) {
    let writes = saving.get(client)
    if (!writes) saving.set(client, (writes = new Map()))
    const key = JSON.stringify([scope, id, historyGeneration])
    const pending = writes.get(key)
    if (pending) return pending
    const operation = send(client, id, landed, current).finally(() => writes.delete(key))
    writes.set(key, operation)
    return operation
  }
  async function recover(client: WakuClient, current: () => boolean) {
    if (!journal || !client.landingReceiptsAvailable) return false
    let changed = false
    for (const [id, { generation: recorded }] of read()) {
      if (!client.connected || !current()) break
      if (recorded !== historyGeneration) {
        if (recorded < historyGeneration) forget(id, recorded)
        continue
      }
      const result = await client.request({
        type: 'workspace',
        operation: { type: 'landingJob', id },
      })
      if (!client.connected || !current()) break
      if (read().get(id)?.generation !== historyGeneration) continue
      if (result.type !== 'workspace' || result.result.type !== 'landingJob')
        throw new Error('Could not recover the landing result.')
      const job = result.result.job
      if (!job || job.state === 'canceled') {
        forget(id)
        continue
      }
      if (job.id !== id || job.kind !== 'land' || job.taskId !== taskId) continue
      if (job.cwd !== cwd) {
        if ((await gitRoot(client, cwd)) !== job.cwd) continue
        if (!client.connected || !current() || read().get(id)?.generation !== historyGeneration)
          break
      }
      if (job.state !== 'finished' || !job.result) continue
      if (job.result.type === 'land' && 'landed' in job.result.outcome) {
        await save(client, id, job.result.outcome.landed, current)
        changed = true
      } else forget(id)
    }
    return changed
  }
  return { remember, save, recover }
}
