import { gitRoot } from './git-file-content'
import type { LandOutcome, WakuClient } from '@waku/client'

type Landed = Extract<LandOutcome, { landed: unknown }>['landed']
type Owner = {
  daemon: string
  taskId: string
  cwd: string
  historyGeneration: number
  incognito: boolean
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

// Store only the lookup key. The daemon remains authoritative for the landing result.
export function landingReceipts(owner: Owner, storage: Storage | null) {
  const { daemon, taskId, cwd, historyGeneration, incognito } = owner
  const scope = 'goddard.one.landing-receipt.v1:' + JSON.stringify([daemon, taskId, cwd])
  const journal = incognito ? null : storage
  function read() {
    const raw = journal?.getItem(scope)
    const entries = new Map<string, number>()
    if (!raw) return entries
    const parsed: unknown = JSON.parse(raw)
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed))
      throw new Error('Invalid landing record.')
    for (const [id, generation] of Object.entries(parsed)) {
      if (
        /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(id) &&
        Number.isSafeInteger(generation)
      )
        entries.set(id, generation)
    }
    return entries
  }
  function remember(id: string) {
    if (incognito) return
    if (!journal) throw new Error('Landing recovery storage unavailable.')
    const entries = read()
    entries.set(id, historyGeneration)
    journal.setItem(scope, JSON.stringify(Object.fromEntries(entries)))
  }
  function forget(id: string, expected = historyGeneration) {
    if (!journal) return
    const entries = read()
    if (entries.get(id) !== expected) return
    entries.delete(id)
    if (entries.size) journal.setItem(scope, JSON.stringify(Object.fromEntries(entries)))
    else journal.removeItem(scope)
  }
  async function send(client: WakuClient, id: string, landed: Landed) {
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
    forget(id)
  }
  function save(client: WakuClient, id: string, landed: Landed) {
    let writes = saving.get(client)
    if (!writes) saving.set(client, (writes = new Map()))
    const key = JSON.stringify([scope, id, historyGeneration])
    const pending = writes.get(key)
    if (pending) return pending
    const operation = send(client, id, landed).finally(() => writes.delete(key))
    writes.set(key, operation)
    return operation
  }
  async function recover(client: WakuClient, current: () => boolean) {
    if (!journal || !client.landingReceiptsAvailable) return false
    let changed = false
    for (const [id, recorded] of read()) {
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
      if (read().get(id) !== historyGeneration) continue
      if (result.type !== 'workspace' || result.result.type !== 'landingJob')
        throw new Error('Could not recover the landing result.')
      const job = result.result.job
      if (!job || job.state === 'canceled') {
        forget(id)
        continue
      }
      if (job.id !== id || job.kind !== 'land' || job.taskId !== taskId) continue
      if (job.cwd !== cwd) {
        if (await gitRoot(client, cwd) !== job.cwd) continue
        if (!client.connected || !current() || read().get(id) !== historyGeneration) break
      }
      if (job.state !== 'finished' || !job.result) continue
      if (job.result.type === 'land' && 'landed' in job.result.outcome) {
        await save(client, id, job.result.outcome.landed)
        changed = true
      } else forget(id)
    }
    return changed
  }
  return { remember, save, recover }
}
