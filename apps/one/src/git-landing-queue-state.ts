import {
  landingStore,
  observedLanding,
  type LandingJob,
  type LandingQueueSnapshot,
  type WakuClient,
} from '@waku/client'
import { proxy } from 'onyxia/valtio'
import { desktopText, type DesktopLocale } from './desktop-language'
import { landingProgress } from './git-landing-labels'

type Session = { id: string; title?: string }
type Row = { id: string; text: string; cancelable: boolean }

export function landingRows(
  snapshot: LandingQueueSnapshot,
  sessions: readonly Session[],
  cwd: string,
  locale: DesktopLocale,
  canceling: ReadonlySet<string>,
) {
  const jobs: LandingJob[] = []
  let total = 0
  for (const job of snapshot.jobs) {
    if (job.state !== 'queued' && job.state !== 'running') continue
    total++
    if (jobs.length < 8) jobs.push(job)
  }
  const wanted = new Set(jobs.flatMap((job) => (job.taskId ? [job.taskId] : [])))
  const titles = new Map<string, string>()
  for (const session of sessions) {
    if (titles.size === wanted.size) break
    if (wanted.has(session.id) && session.title) titles.set(session.id, session.title)
  }
  const rows = jobs.map((job) => {
    const title =
      (job.taskId && titles.get(job.taskId)) ||
      (job.kind === 'submit'
        ? desktopText(locale, 'git_panel.land_queue_submit')
        : (job.base ?? cwd))
    const pending = canceling.has(job.id)
    const label = landingProgress(locale, {
      job,
      phase: pending ? 'canceling' : 'known',
      error: null,
    })
    return {
      id: job.id,
      text: title + ' · ' + label,
      cancelable: job.state === 'queued' && !pending,
    }
  })
  return { total, rows }
}

// A task's landing receipt cannot describe other worktrees or employee submissions.
// Resolve this checkout's queue once per connection, then follow its revision stream.
export function gitLandingQueue(
  client: WakuClient,
  cwd: string,
  taskId: string,
  locale: DesktopLocale,
  sessions: () => readonly Session[],
) {
  const state = proxy<{ total: number; rows: Row[]; unavailable: boolean; error: string | null }>({
    total: 0,
    rows: [],
    unavailable: false,
    error: null,
  })
  let snapshot: LandingQueueSnapshot | null = null
  let generation = 0
  let reading: Promise<void> | null = null
  let dirty = false
  let connected = false
  const canceling = new Set<string>()
  function publish() {
    if (!snapshot) return
    const next = landingRows(snapshot, sessions(), cwd, locale, canceling)
    state.total = next.total
    if (
      state.rows.length !== next.rows.length ||
      next.rows.some((row, index) => {
        const previous = state.rows[index]
        return (
          row.id !== previous?.id ||
          row.text !== previous.text ||
          row.cancelable !== previous.cancelable
        )
      })
    )
      state.rows = next.rows
  }
  function reset() {
    generation++
    connected = dirty = false
    reading = null
    snapshot = null
    canceling.clear()
    state.total = 0
    state.rows = []
    state.unavailable = false
    state.error = null
  }
  // A cancel may finish during an older read. Its caller must wait for
  // the trailing refresh before enabling that row again.
  function refresh(): Promise<void> {
    if (!connected || !client.connected || !client.landingQueueAvailable) return Promise.resolve()
    if (reading) {
      dirty = true
      return reading
    }
    const owner = generation
    reading = read(owner).finally(() => {
      if (owner !== generation) return
      reading = null
      if (dirty) {
        dirty = false
        return refresh()
      }
    })
    return reading
  }
  async function read(owner: number) {
    try {
      const queue = snapshot?.queueId
      const reply = await client.request({
        type: 'workspace',
        operation:
          queue && !state.unavailable
            ? { type: 'landingSnapshot', queue_id: queue }
            : { type: 'landingQueue', cwd },
      })
      if (owner !== generation) return
      if (reply.type !== 'workspace' || reply.result.type !== 'landingQueue') throw new Error()
      const next = reply.result.snapshot
      if (queue && !state.unavailable && next.queueId !== queue) throw new Error()
      if (next.jobs.some((job) => job.queueId !== next.queueId)) throw new Error()
      if (
        snapshot &&
        next.epoch === snapshot.epoch &&
        next.queueId === snapshot.queueId &&
        next.revision < snapshot.revision
      )
        return
      snapshot = next
      state.unavailable = false
      publish()
    } catch {
      if (owner === generation) state.unavailable = true
    }
  }
  function start() {
    const unsubscribe = client.subscribeLandingQueue((queue, revision) => {
      if (!snapshot || (queue === snapshot.queueId && revision > snapshot.revision)) void refresh()
    })
    const disconnect = client.subscribeConnectionState((phase) => {
      reset()
      connected = phase === 'connected'
      if (connected) void refresh()
    })
    // A missed notification must not leave a finished job cancelable.
    const timer = setInterval(refresh, 5000)
    return () => {
      clearInterval(timer)
      unsubscribe()
      disconnect()
      reset()
    }
  }
  async function cancel(id: string) {
    if (
      !connected ||
      !client.connected ||
      !client.landingQueueAvailable ||
      state.unavailable ||
      canceling.has(id) ||
      !state.rows.some((row) => row.id === id && row.cancelable)
    )
      return
    const owner = generation
    canceling.add(id)
    state.error = null
    publish()
    try {
      // Use the existing task projection when it owns this exact job so
      // transcript receipts and the Land button observe cancellation too.
      const own = observedLanding(client, taskId, cwd)
      if (own?.job?.id === id) {
        if (own.phase === 'known' && own.job.state === 'queued')
          await landingStore(client).cancel(taskId, cwd)
        return
      }
      const reply = await client.request({
        type: 'workspace',
        operation: { type: 'cancelQueuedLanding', id },
      })
      if (owner !== generation) return
      if (
        reply.type !== 'workspace' ||
        reply.result.type !== 'landingCanceled' ||
        reply.result.outcome === 'notFound'
      )
        throw new Error(desktopText(locale, 'git_panel.land_status_unavailable'))
    } catch (error) {
      if (owner === generation)
        state.error =
          error instanceof Error
            ? error.message
            : desktopText(locale, 'git_panel.land_status_unavailable')
    } finally {
      if (owner === generation) {
        await refresh()
        if (owner === generation) {
          canceling.delete(id)
          publish()
        }
      }
    }
  }
  return { state, start, refresh, cancel }
}
