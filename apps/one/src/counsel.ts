import {
  bossRequest,
  type AgentSession,
  type CounselDecision,
  type CounselRecommendation,
  type CounselState,
  type TranscriptWindow,
  type WakuClient,
} from '@waku/client'
import { proxy } from 'onyxia/valtio'
import type { PresentedRow } from './transcript-tail'

export type Recommendation = Omit<CounselRecommendation, 'sources'> & {
  sources: readonly CounselRecommendation['sources'][number][]
}
export type AdviceRow = { kind: 'counsel'; key: string; record: Recommendation; entryId?: string }
export const emptyAdvice = proxy<{ current: CounselState | null }>({ current: null })

export function counselDraftEdit(value: string, prompt: string) {
  if (value.startsWith(prompt)) return
  const prefix = prompt + '\n\n'
  return { value: prefix + value, cursor: prefix.length }
}

export function createAdvice(client: WakuClient | null, refresh: () => void) {
  const state = proxy<{
    current: CounselState | null
    pending: string | null
    error: { id: string; message: string } | null
    expanded: Record<string, number>
  }>({ current: null, pending: null, error: null, expanded: {} })
  let generation = 0
  function apply(next: CounselState | null) {
    const previous = state.current
    if (!next || previous?.sessionId !== next.sessionId) {
      generation++
      state.pending = null
      state.error = null
      state.expanded = {}
    } else if (previous && next.revision <= previous.revision) return
    for (const id of Object.keys(state.expanded)) {
      const latest = next?.recommendations.find((r) => r.id === id)
      if (
        !latest ||
        latest.revision !== state.expanded[id] ||
        latest.instruction !== previous?.recommendations.find((r) => r.id === id)?.instruction
      )
        delete state.expanded[id]
    }
    state.current = next
  }
  function current(session: string, record: Recommendation) {
    const latest = state.current?.recommendations.find((r) => r.id === record.id)
    return (
      !!client?.connected &&
      state.current?.sessionId === session &&
      latest?.revision === record.revision &&
      latest.instruction === record.instruction &&
      latest.status === record.status
    )
  }
  function toggle(session: string, record: Recommendation) {
    if (!current(session, record)) return
    if (state.expanded[record.id] === record.revision) delete state.expanded[record.id]
    else state.expanded[record.id] = record.revision
  }
  async function decide(session: string, record: Recommendation, decision: CounselDecision) {
    if (
      !client ||
      state.pending ||
      !current(session, record) ||
      (record.status !== 'proposed' && record.status !== 'later') ||
      (decision === 'later' && record.status === 'later') ||
      (decision === 'approve' && state.expanded[record.id] !== record.revision)
    )
      return
    const visit = generation
    state.pending = record.id
    state.error = null
    try {
      const result = await bossRequest(client, {
        type: 'counsel',
        action: { type: 'decide', id: record.id, expectedRevision: record.revision, decision },
      })
      if (visit !== generation) return
      if (result.type !== 'counsel' || result.state.sessionId !== session)
        throw new Error('The Counsel conversation changed.')
      apply(result.state)
    } catch (error) {
      if (visit === generation)
        state.error = {
          id: record.id,
          message: error instanceof Error ? error.message : String(error),
        }
    } finally {
      if (visit === generation) {
        state.pending = null
        refresh()
      }
    }
  }
  return { client, state, apply, current, toggle, decide }
}

export function spliceAdvice(
  rows: PresentedRow[],
  records: readonly Recommendation[] | undefined,
  session: Pick<AgentSession, 'messages'> | null,
  page?: TranscriptWindow,
) {
  if (!records?.length) return rows
  const owners = new Map<string, string | null>()
  for (const message of session?.messages ?? []) owners.set(message.id, message.turn_id ?? null)
  for (const { data, turnId } of page?.entries ?? [])
    if (data.kind === 'message') {
      const turn = data.message.turn_id ?? turnId
      owners.set(data.message.id, turn ?? null)
    }
  const messages = new Map<string, number>(),
    turns = new Map<string, number>()
  rows.forEach((row, i) => {
    if (row.kind === 'working' || row.kind === 'counsel') return
    if (row.kind === 'message') messages.set(row.message.id, i + 1)
    const turn =
      row.kind === 'message'
        ? row.message.turn_id
        : row.kind === 'turn-fold'
          ? row.turn.id
          : row.turnId
    if (turn) turns.set(turn, i + 1)
  })
  const inserts = new Map<number, AdviceRow[]>()
  for (const record of records) {
    const anchor = record.anchor
    const after = anchor ? (messages.get(anchor) ?? turns.get(owners.get(anchor) ?? '')) : undefined
    if (after == null && (page?.hasMoreBefore || page?.hasMoreAfter)) {
      if (anchor ? !owners.has(anchor) : page.hasMoreAfter) continue
    }
    const index = after ?? rows.length
    const group = inserts.get(index) ?? []
    group.push({
      kind: 'counsel',
      key: 'counsel-' + record.id,
      record,
      entryId: anchor ?? undefined,
    })
    inserts.set(index, group)
  }
  const result: PresentedRow[] = []
  for (let i = 0; i <= rows.length; i++) {
    const cards = inserts.get(i)
    if (cards) result.push(...cards)
    if (i < rows.length) result.push(rows[i]!)
  }
  return result
}
