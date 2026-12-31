import type { DesktopLocale } from './desktop-language'
import { landingJobMessage, landingMessage, landingOutcomeMessage } from './landing-message'
import { gitRoot } from './git-file-content'
import type {
  AgentSession,
  LandingJob,
  LandOutcome,
  Message,
  Project,
  WakuClient,
} from '@waku/client'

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

// A fast completion can arrive before the daemon acknowledges the initial row.
const starting = new WeakMap<WakuClient, Map<string, Promise<boolean>>>()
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
export function landingReceipts(owner: Owner, storage: Storage | null, locale: DesktopLocale = 'en') {
  const { daemon, taskId, cwd, historyGeneration, incognito } = owner
  const scope = 'goddard.one.landing-receipt.v1:' + JSON.stringify([daemon, taskId, cwd])
  const journal = incognito ? null : storage
  const live = new Map<string, Recipient[]>()
  function read() {
    const raw = journal?.getItem(scope)
    const entries = new Map<
      string,
      { generation: number; linked: Recipient[]; progress: boolean | 'saved' }
    >()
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
      const flag = (parsed as Record<string, unknown>)['progress:' + id]
      const progress = flag === 'saved' ? flag : flag === true
      entries.set(id, { generation, linked, progress })
    }
    return entries
  }
  function write(entries: ReturnType<typeof read>) {
    if (!entries.size) return journal?.removeItem(scope)
    // Keep v1 job-to-generation entries readable by clients without linked notices.
    const data: Record<string, number | Recipient[] | boolean | 'saved'> = {}
    for (const [id, { generation, linked, progress }] of entries) {
      data[id] = generation
      if (progress) data['progress:' + id] = progress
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
    entries.set(id, { generation: historyGeneration, linked, progress: false })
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
  function pendingProgress() {
    return [...read()]
      .filter(([, entry]) => entry.progress && entry.generation === historyGeneration)
      .map(([id]) => id)
  }
  async function post(client: WakuClient, receipt: Message, settled: boolean) {
    const response = await client.request(
      { type: 'saveLandingReceipt', historyGeneration, receipt, settled },
      taskId,
    )
    if (response.type !== 'ack')
      throw new Error('The daemon did not acknowledge the landing notice.')
  }
  function startProgress(client: WakuClient, receipt: Message) {
    const entries = read()
    const entry = entries.get(receipt.id)
    if (!entry || entry.progress || entry.generation !== historyGeneration) return
    entry.progress = true
    write(entries)
    let writes = starting.get(client)
    if (!writes) starting.set(client, (writes = new Map()))
    const key = JSON.stringify([scope, receipt.id, historyGeneration])
    const pending = post(client, receipt, false)
      .then(() => {
        const latest = read()
        const row = latest.get(receipt.id)
        if (row?.generation === historyGeneration && row.progress === true) {
          row.progress = 'saved'
          write(latest)
        }
        return true
      })
      .catch(() => false)
    writes.set(key, pending)
    void pending.then(() => writes.delete(key))
    return pending
  }
  async function send(client: WakuClient, receipt: Message, current: () => boolean) {
    const id = receipt.id
    const opening = starting.get(client)?.get(JSON.stringify([scope, id, historyGeneration]))
    let progress
    try {
      progress = read().get(id)?.progress
    } catch {
      // A storage failure must not suppress the primary daemon receipt.
    }
    // Insertion is idempotent. On recovery the initial write may never have
    // reached the daemon, while settlement alone cannot create a missing row.
    if (progress !== 'saved' && (!opening || !(await opening))) await post(client, receipt, false)
    if (progress) await post(client, receipt, true)
    if (receipt.notice?.type !== 'landed') {
      forget(id)
      return
    }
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
  function persist(client: WakuClient, receipt: Message, current: () => boolean) {
    const id = receipt.id
    let writes = saving.get(client)
    if (!writes) saving.set(client, (writes = new Map()))
    const key = JSON.stringify([scope, id, historyGeneration])
    const pending = writes.get(key)
    if (pending) return pending
    const operation = send(client, receipt, current).finally(() => writes.delete(key))
    writes.set(key, operation)
    return operation
  }
  function save(client: WakuClient, id: string, landed: Landed, current = () => client.connected) {
    return persist(client, landingOutcomeMessage(id, { landed }, locale), current)
  }
  async function finishProgress(
    client: WakuClient,
    job: LandingJob,
    current = () => client.connected,
  ) {
    if (
      !pendingProgress().includes(job.id) ||
      job.taskId !== taskId ||
      job.kind !== 'land' ||
      (job.state !== 'finished' && job.state !== 'canceled')
    )
      return false
    const receipt = landingJobMessage(job, locale)
    if (!receipt) return false
    await persist(client, receipt, current)
    return true
  }
  async function recover(
    client: WakuClient,
    current: () => boolean,
    onProgress?: (message: Message) => void,
  ) {
    if (!journal || !client.landingReceiptsAvailable) return false
    let changed = false
    for (const [id, { generation: recorded, progress }] of read()) {
      if (onProgress && !progress) continue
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
      if (!job) {
        if (progress) {
          const message = landingMessage(
            id,
            'Landing result expired or daemon restarted; inspect the worktree before retrying.',
          )
          await persist(client, message, current)
          if (current()) onProgress?.(message)
          changed = true
        } else forget(id)
        continue
      }
      if (job.id !== id || job.kind !== 'land' || job.taskId !== taskId) continue
      if (job.cwd !== cwd) {
        if ((await gitRoot(client, cwd)) !== job.cwd) continue
        if (!client.connected || !current() || read().get(id)?.generation !== historyGeneration)
          break
      }
      if (progress && (await finishProgress(client, job, current))) {
        const message = landingJobMessage(job, locale)
        if (message && current()) onProgress?.(message)
        changed = true
        continue
      }
      if (job.state === 'canceled') {
        forget(id)
        continue
      }
      if (job.state !== 'finished' || !job.result) continue
      if (job.result.type === 'land' && 'landed' in job.result.outcome) {
        await save(client, id, job.result.outcome.landed, current)
        changed = true
      } else forget(id)
    }
    return changed
  }
  return { remember, save, recover, pendingProgress, startProgress, finishProgress }
}
