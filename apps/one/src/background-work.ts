import type { ActivityItem, AgentSession, WakuClient, WireTranslation } from '@waku/client'
import { utf8Length } from './utf8'

const statuses = [
  'starting',
  'running',
  'monitoring',
  'stopping',
  'completed',
  'failed',
  'stopped',
  'lost',
] as const
type Status = (typeof statuses)[number]
type WorkKey = { kind: 'process' | 'monitor' | 'subagent'; providerId: string }
export type WorkItem = {
  key: WorkKey
  title: string
  titleI18n?: WireTranslation
  status: Status
  background: boolean
  canStop: boolean
  controlId?: string | null
  originActivityId?: string | null
  command?: string | null
  cwd?: string | null
  role?: string | null
  model?: string | null
  detail?: string | null
  output?: string | null
  outputTruncated: boolean
  startedAtMs: number
  updatedAtMs: number
  durationMs?: number | null
  exitCode?: number | null
}
const limit = 512 * 1024
export function workId(key: WorkKey) {
  return JSON.stringify([key.kind, key.providerId])
}
export function workLive(item: WorkItem) {
  return ['starting', 'running', 'monitoring', 'stopping'].includes(item.status)
}
export function canStop(item: WorkItem) {
  return workLive(item) && item.status !== 'stopping' && item.canStop && !!item.controlId
}
function record(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value)
}
function keyValid(key: unknown): key is WorkKey {
  return (
    record(key) &&
    typeof key.providerId === 'string' &&
    ['process', 'monitor', 'subagent'].some((kind) => key.kind === kind)
  )
}
function valid(item: unknown): item is WorkItem {
  return (
    record(item) &&
    keyValid(item.key) &&
    typeof item.title === 'string' &&
    statuses.some((status) => status === item.status) &&
    typeof item.background === 'boolean' &&
    typeof item.canStop === 'boolean' &&
    Number.isFinite(item.startedAtMs) &&
    Number.isFinite(item.updatedAtMs) &&
    ['command', 'controlId', 'originActivityId', 'detail', 'role', 'model', 'cwd', 'output'].every(
      (key) => item[key] == null || typeof item[key] === 'string',
    )
  )
}

export function elapsedWork(item: WorkItem, now: number) {
  const seconds = Math.floor(
    Math.max(0, item.durationMs ?? (workLive(item) ? now : item.updatedAtMs) - item.startedAtMs) /
      1000,
  )
  const two = (n: number) => String(n % 60).padStart(2, '0')
  return seconds < 60
    ? seconds + 's'
    : seconds < 3600
      ? Math.floor(seconds / 60) + 'm ' + two(seconds) + 's'
      : Math.floor(seconds / 3600) + 'h ' + two(Math.floor(seconds / 60)) + 'm'
}

// Reproduce the desktop log projection, including progress lines written in place.
export function renderWorkOutput(raw: string) {
  if (!/[\r\x1b]/.test(raw)) return raw
  const lines: string[] = []
  let line: string[] = [],
    column = 0
  const chars = raw[Symbol.iterator]()
  let next = chars.next()
  while (!next.done) {
    const ch = next.value
    next = chars.next()
    if (ch === '\x1b' && next.value === '[') {
      let params = ''
      for (next = chars.next(); !next.done; next = chars.next()) {
        const code = next.value
        if (code >= '@' && code <= '~') {
          if (code === 'K') {
            if (!params || params === '0') line.length = Math.min(line.length, column)
            if (params === '1') line.fill(' ', 0, column + 1)
            if (params === '2') line = []
          }
          next = chars.next()
          break
        }
        params += code
      }
    } else if (ch === '\r') column = 0
    else if (ch === '\n') {
      lines.push(line.join('') + '\n')
      line = []
      column = 0
    } else {
      while (line.length < column) line.push(' ')
      line[column++] = ch
    }
  }
  return lines.join('') + line.join('')
}

export function createBackgroundWork(client: WakuClient, taskId: string, runtimeId: string) {
  const items = new Map<string, WorkItem>()
  const sizes = new Map<string, number>()
  const listeners = new Set<() => void>()
  let snapshot: readonly WorkItem[] = []
  let summary: readonly WorkItem[] = []
  const byActivity = new Map<string, WorkItem>()
  let timer: ReturnType<typeof setTimeout> | undefined
  let retired = false
  function publish(outputOnly = false) {
    clearTimeout(timer)
    timer = undefined
    const latest = Array.from(items.values()).reverse()
    const exited = (item: WorkItem) => item.key.kind !== 'subagent' && !workLive(item)
    const settled = latest.filter((item) => !workLive(item))
    for (const item of settled.slice(24)) remove(workId(item.key))
    snapshot = [
      ...latest.filter((item) => items.has(workId(item.key)) && !exited(item)),
      ...latest.filter((item) => items.has(workId(item.key)) && exited(item)).slice(0, 5),
    ]
    // Streaming text must not invalidate the task header or its menu.
    if (!outputOnly) {
      summary = snapshot
      byActivity.clear()
      for (const item of items.values()) {
        if (item.originActivityId) byActivity.set(item.originActivityId, item)
      }
    }
    for (const listener of listeners) listener()
  }
  function remove(id: string) {
    items.delete(id)
    sizes.delete(id)
  }
  function output(item: WorkItem, text: string, bytes: number) {
    if (bytes > limit) {
      let cut = 0
      for (const ch of text) {
        cut += ch.length
        bytes -= utf8Length(ch)
        if (bytes <= limit) break
      }
      text = text.slice(cut)
      item.outputTruncated = true
    }
    item.output = text
    sizes.set(workId(item.key), bytes)
  }
  function upsert(incoming: WorkItem) {
    const id = workId(incoming.key)
    const previous = items.get(id)
    if (
      !incoming.background &&
      !previous?.background &&
      !workLive(incoming) &&
      incoming.key.kind !== 'subagent'
    ) {
      remove(id)
      return
    }
    const next = { ...incoming }
    if (previous) {
      if (!incoming.title) {
        next.title = previous.title
        next.titleI18n = previous.titleI18n
      }
      for (const field of [
        'controlId',
        'originActivityId',
        'command',
        'detail',
        'cwd',
        'role',
        'model',
      ] as const)
        next[field] ??= previous[field]
      next.durationMs ??= previous.durationMs
      next.exitCode ??= previous.exitCode
      next.background ||= previous.background
      next.startedAtMs = Math.min(previous.startedAtMs, next.startedAtMs)
      next.updatedAtMs = Math.max(previous.updatedAtMs, next.updatedAtMs)
      if (previous.status === 'stopping' && workLive(next)) next.status = 'stopping'
      next.canStop = workLive(next) && (next.canStop || previous.canStop)
      if (incoming.output == null) {
        next.output = previous.output
        next.outputTruncated = previous.outputTruncated
      }
    }
    if (incoming.output != null) output(next, incoming.output, utf8Length(incoming.output))
    items.set(id, next)
  }
  function mergeCommand(provider: AgentSession['provider'], activity: ActivityItem) {
    // Codex and Claude supply their own process registry, including stop controls.
    if (retired || provider === 'codex' || provider === 'claude' || activity.kind !== 'command')
      return
    const providerId = activity.source_id ?? activity.id
    const key = { kind: 'process' as const, providerId }
    const previous = items.get(workId(key))
    if (previous?.background || previous?.controlId) return
    const now = Date.now()
    upsert({
      key,
      originActivityId: providerId,
      title: activity.title,
      titleI18n: activity.title_i18n ?? undefined,
      detail: activity.detail,
      command: activity.display_target,
      output: activity.output,
      outputTruncated: !!activity.output_truncated,
      background: false,
      canStop: false,
      startedAtMs: now,
      updatedAtMs: now,
      status: !activity.complete ? 'running' : activity.failed ? 'failed' : 'completed',
    })
    return true
  }
  function restoreCommands(session: AgentSession) {
    const turn = session.turns.at(-1)
    if (session.status === 'background') return
    if (turn?.status !== 'running' || session.provider === 'codex' || session.provider === 'claude')
      return
    let changed = false
    for (const block of session.transcript_blocks) {
      if (block.turn_id !== turn.id || block.content.kind !== 'activities') continue
      for (const activity of block.content.data) {
        if (!activity.complete && mergeCommand(session.provider, activity)) changed = true
      }
    }
    if (changed) publish()
  }
  function finish(id: string, item: WorkItem, status: Status) {
    items.set(id, { ...item, status, canStop: false, updatedAtMs: Date.now() })
  }
  function receive(event: unknown) {
    if (retired || !record(event)) return
    if (event.type === 'upsert' && valid(event)) upsert(event)
    else if (event.type === 'reconcileLive' || event.type === 'reconcileProcesses') {
      if (!Array.isArray(event.items) || !event.items.every(valid)) return
      const present = new Set(event.items.map((item) => workId(item.key)))
      for (const [id, item] of items)
        if (
          item.background &&
          workLive(item) &&
          !present.has(id) &&
          (event.type === 'reconcileLive' || item.key.kind !== 'subagent')
        )
          finish(id, item, 'lost')
      event.items.forEach(upsert)
    } else {
      const key = event.type === 'stopRequested' ? event : event.key
      if (!keyValid(key)) return
      const id = workId(key),
        item = items.get(id)
      if (!item) return
      if (event.type === 'outputDelta' && typeof event.delta === 'string' && event.delta) {
        const next = { ...item, updatedAtMs: Date.now() }
        output(
          next,
          (item.output ?? '') + event.delta,
          (sizes.get(id) ?? 0) + utf8Length(event.delta),
        )
        items.set(id, next)
        timer ??= setTimeout(() => publish(true), 100)
        return
      }
      if (!workLive(item)) return
      if (event.type === 'stopRequested')
        items.set(id, { ...item, status: 'stopping', updatedAtMs: Date.now() })
      else if (event.type === 'stopFailed' && typeof event.message === 'string')
        items.set(id, {
          ...item,
          status: key.kind === 'monitor' ? 'monitoring' : 'running',
          detail: event.message,
          updatedAtMs: Date.now(),
        })
      else return
    }
    publish()
  }
  function settle(status: 'completed' | 'failed' | 'stopped', expiredOnly = false) {
    let changed = false
    for (const [id, item] of items) {
      if (item.background || !workLive(item)) continue
      if (
        expiredOnly
          ? item.status !== 'stopping' || Date.now() - item.updatedAtMs < 15000
          : item.status === 'stopping' && status === 'stopped'
      )
        continue
      if (item.key.kind === 'subagent') finish(id, item, status)
      else remove(id)
      changed = true
    }
    if (changed) publish()
  }
  async function stop(shown: WorkItem) {
    const id = workId(shown.key)
    const item = items.get(id)
    if (
      retired ||
      !client.connected ||
      !item ||
      !canStop(item) ||
      !item.controlId ||
      item.controlId !== shown.controlId ||
      item.startedAtMs !== shown.startedAtMs
    )
      return
    receive({ type: 'stopRequested', ...item.key })
    try {
      const response = await client.request(
        { type: 'stopBackgroundWork', key: item.key, controlId: item.controlId },
        taskId,
        runtimeId,
        { timeoutMs: 15000 },
      )
      if (response.type !== 'ack') throw new Error('Stop was not confirmed.')
    } catch {
      const current = items.get(id)
      if (current?.status === 'stopping' && current.controlId === item.controlId)
        receive({ type: 'stopFailed', key: item.key, message: 'Stop was not confirmed.' })
    }
  }
  return {
    taskId,
    runtimeId,
    receive,
    settle,
    observeCommand(provider: AgentSession['provider'], activity: ActivityItem) {
      if (mergeCommand(provider, activity)) publish()
    },
    restoreCommands,
    forActivity: (sourceId: string) => byActivity.get(sourceId),
    subscribe(listener: () => void) {
      listeners.add(listener)
      return () => {
        listeners.delete(listener)
      }
    },
    getSnapshot: () => snapshot,
    getSummary: () => summary,
    refresh() {
      if (retired || !client.connected) return
      settle('stopped', true)
      void client.notify({ type: 'refreshBackgroundWork' }, taskId, runtimeId).catch(() => {})
    },
    stop,
    stopForeground(owner: WakuClient, session: string, runtime: string) {
      if (retired || client !== owner || taskId !== session || runtimeId !== runtime) return false
      // Start every stop before cancelling the turn, without waiting for provider replies.
      for (const item of items.values()) if (!item.background && canStop(item)) void stop(item)
      return true
    },
    retire() {
      if (retired) return
      retired = true
      for (const [id, item] of items) if (workLive(item)) finish(id, item, 'lost')
      publish()
    },
  }
}
export type BackgroundWork = ReturnType<typeof createBackgroundWork>
