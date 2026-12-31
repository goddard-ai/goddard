import type { AgentSession, TranscriptWindow } from '@waku/client'
import { proxy } from 'onyxia/valtio'
import type { TranscriptRow } from './transcript-rows'

type Notice = {
  id: string
  content: string
  createdAt: number
  after: number | null
  speech?: boolean
  turnId?: string | null
}
type StoragePort = Pick<Storage, 'getItem' | 'setItem'>
type Page = Pick<TranscriptWindow, 'messageBase' | 'messageCount' | 'entries' | 'hasMoreAfter'>
type Session = Pick<AgentSession, 'messages'>
export const emptyBossNotices = proxy<{ items: Notice[] }>({ items: [] })

function read(storage: StoragePort, key: string): Notice[] {
  const parsed: unknown = JSON.parse(storage.getItem(key) ?? '[]')
  if (!Array.isArray(parsed)) return []
  return parsed.filter(
    (row): row is Notice =>
      row &&
      typeof row.id === 'string' &&
      typeof row.content === 'string' &&
      (row.speech === undefined || row.speech === true) &&
      (row.turnId == null || typeof row.turnId === 'string') &&
      Number.isSafeInteger(row.createdAt) &&
      (row.after === null || (Number.isSafeInteger(row.after) && row.after >= 0)),
  )
}

// Managed transcripts are daemon-owned. SaveTaskState would merge metadata
// and user queues, but discard client-written messages.
export function bossNotices(sessionId: string, generation: number) {
  const state = proxy<{ items: Notice[] }>({ items: [] })
  let target: { storage: StoragePort; key: string } | undefined
  let count: number | null = null
  function persist() {
    if (!target) return
    try {
      const { storage, key } = target
      const items = new Map(read(storage, key).map((item) => [item.id, item]))
      for (const item of state.items) items.set(item.id, item)
      storage.setItem(key, JSON.stringify([...items.values()]))
    } catch {
      // Keep messages visible for this visit if the desktop store is unavailable.
    }
  }
  function attach(scope: string, storage: StoragePort) {
    const key = 'goddard.one.boss-notices.v1.' + JSON.stringify([scope, sessionId, generation])
    if (target) return
    target = { storage, key }
    try {
      const existing = read(storage, key)
      const pending = state.items
      state.items = [...existing, ...pending]
      if (pending.length) persist()
    } catch {
      // Never overwrite unreadable stored history.
    }
  }
  function append(content: string) {
    state.items.push({
      id: crypto.randomUUID(),
      createdAt: Math.floor(Date.now() / 1000),
      content,
      after: count,
    })
    persist()
  }
  function spoken(requestId: string, parts: string[], turnId: string | null) {
    if (state.items.some((item) => item.id === requestId)) return
    state.items.push({
      id: requestId,
      createdAt: Math.floor(Date.now() / 1000),
      content: parts.join(' '),
      after: count,
      speech: true,
      turnId,
    })
    persist()
  }
  function observe(session: Session | null, page?: Page) {
    count = page
      ? Math.max(page.messageCount, page.messageBase + (session?.messages.length ?? 0))
      : (session?.messages.length ?? null)
    if (count === null) return
    let changed = false
    for (const item of state.items)
      if (item.after === null) {
        item.after = count
        changed = true
      }
    if (changed) persist()
  }
  return { sessionId, state, attach, append, spoken, observe }
}
export type BossNotices = ReturnType<typeof bossNotices>

// Message indexes are absolute within a history generation, unlike the
// window's visible row numbers, which omit hidden prompts and folded activity.
export function withBossNotices(
  rows: TranscriptRow[],
  notices: readonly Notice[],
  session: Session | null,
  page?: Page,
) {
  if (!notices.length) return rows
  const base = page?.messageBase ?? 0
  const ids = session
    ? session.messages.map((message) => message.id)
    : (page?.entries.flatMap((entry) =>
        entry.data.kind === 'message' ? [entry.data.message.id] : [],
      ) ?? [])
  const positions = new Map(ids.map((id, i) => [id, base + i]))
  const visible = notices.filter((item) =>
    item.after === null
      ? !page?.hasMoreAfter
      : item.after >= base && (item.after < base + ids.length || !page?.hasMoreAfter),
  )
  if (!visible.length) return rows
  // A second window can persist a failure from an older page after a newer one.
  visible.sort((a, b) => (a.after ?? Infinity) - (b.after ?? Infinity) || a.createdAt - b.createdAt)
  const result: TranscriptRow[] = []
  let next = 0
  function insert(before: number, entryId?: string) {
    while (next < visible.length) {
      const item = visible[next]!
      if ((item.after ?? Infinity) > before) break
      if (item.speech) {
        result.push({
          kind: 'activity-group',
          key: 'boss-speech-' + item.id,
          turnId: item.turnId,
          localAnchor: entryId ?? ids.at(-1) ?? null,
          items: [
            {
              activity: {
                id: item.id,
                source_id: null,
                kind: 'tool',
                title: 'Spoken aloud',
                detail: item.content,
                complete: true,
                failed: false,
              },
              payloads: [],
            },
          ],
        })
        next++
        continue
      }
      result.push({
        kind: 'message',
        key: 'boss-notice-' + item.id,
        partial: false,
        localAnchor: entryId ?? ids.at(-1) ?? null,
        message: {
          id: item.id,
          content: item.content,
          role: 'system',
          turn_id: null,
          created_at: item.createdAt,
          streaming: false,
        },
      })
      next++
    }
  }
  for (const row of rows) {
    const id =
      row.kind === 'message' ? row.message.id : row.kind === 'report' ? row.entryId : undefined
    const index = id && positions.get(id)
    if (typeof index === 'number') insert(index, id)
    result.push(row)
  }
  insert(Infinity)
  return result
}
