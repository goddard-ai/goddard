import { markerSlot, type MarkerSlot } from './marker-viewport'
import { actionJournal } from './action-journal'
import { resetMarkerHistory } from './marker-journal'
import type { AgentSession, WakuClient } from '@waku/client'
import { proxy } from 'onyxia/valtio'
import { routingReady } from './auto-route'
import { suggestions } from './suggestion-settings'
import { suggestedPrompts } from './suggested-prompts'
import { turnEvaluation } from './turn-evaluation'
import { statusQuestions, statusVerdict } from './turn-status'

type Verdict = ReturnType<typeof statusVerdict> & {
  session: string
  generation: number
  float: MarkerSlot
}
const empty = proxy<Record<string, Verdict | undefined>>({})
let clients = new WeakMap<WakuClient, typeof empty>()
export function statusStore(client: WakuClient | null) {
  if (!client) return empty
  let store = clients.get(client)
  if (!store) clients.set(client, (store = proxy<Record<string, Verdict | undefined>>({})))
  return store
}
let pending = new WeakMap<WakuClient, Map<string, { turn: string }>>()
let latest = new WeakMap<WakuClient, Map<string, string>>()
// Disabling the experiment discards cached suggestions and in-flight verdicts
// across every transport. Re-enabling only scores newly witnessed turns.
export function clearStatusMarkers() {
  resetMarkerHistory()
  clients = new WeakMap()
  pending = new WeakMap()
  latest = new WeakMap()
}
export function forgetStatus(client: WakuClient | null) {
  if (!client) return
  pending.delete(client)
  latest.delete(client)
  const store = clients.get(client)
  if (store) for (const key of Object.keys(store)) delete store[key]
}
export function dismissStatus(client: WakuClient, taskId: string) {
  pending.get(client)?.delete(taskId)
  const turn = latest.get(client)?.get(taskId)
  const verdict = turn && clients.get(client)?.[turn]
  if (verdict) {
    verdict.action = undefined
    verdict.reserved = false
    latest.get(client)?.delete(taskId)
  }
}

// Only the transition from a witnessed busy task can spend an evaluation.
// The follow-up observer already hydrated this session for the queue.
export async function witnessStatus(client: WakuClient, task: AgentSession, settled: boolean) {
  const turn = task.turns.at(-1)
  const id = task.id
  if (
    !turn ||
    turn.status !== 'completed' ||
    task.incognito ||
    task.planning ||
    task.boss_managed ||
    task.archived_at != null ||
    task.status !== 'idle'
  ) {
    pending.get(client)?.delete(id)
    return
  }
  if (!settled || !client.connected || !suggestions.state.markers) return
  const store = statusStore(client)
  if (store[turn.id]) return
  let requests = pending.get(client)
  if (!requests) pending.set(client, (requests = new Map()))
  if (requests.get(id)?.turn === turn.id) return
  const token = { turn: turn.id }
  requests.set(id, token)
  const valid = () =>
    pending.get(client)?.get(id) === token && client.connected && suggestions.state.markers
  try {
    const config = await client.request({ type: 'getSettings' })
    if (!valid() || config.type !== 'settings' || !routingReady(config.settings)) return
    const state = turnEvaluation(task, turn.id)
    const questions = statusQuestions(state, suggestedPrompts.state.overrides)
    const reply = await client.request(
      { type: 'evaluate', state, questions, feature: 'turn-status', timeoutSecs: null },
      id,
    )
    if (!valid() || reply.type !== 'evaluation') return
    let active = latest.get(client)
    if (!active) latest.set(client, (active = new Map()))
    active.set(id, turn.id)
    const verdict = statusVerdict(reply.evaluation.answers, questions)
    actionJournal(client).verdict(id, turn.id, reply.evaluation.answers.ending, verdict)
    store[turn.id] = {
      float: markerSlot(),
      session: id,
      generation: task.history_generation ?? 0,
      ...verdict,
    }
    return verdict.visible.some((marker) => marker.id === 'decision')
  } catch {
    // Missing verdicts leave ordinary composer and transcript behavior intact.
  } finally {
    if (requests.get(id) === token) requests.delete(id)
  }
}
