import { createMarkerJournal } from './marker-journal'
import type { AgentSession, EvalAnswer, WakuClient } from '@waku/client'
import { isPromptId, type PromptId } from './suggested-prompts'
import { suggestions } from './suggestion-settings'

const operations = [
  'commit',
  'push',
  'sync',
  'sync-base',
  'land',
  'rebase',
  'revert',
  'terminal-command',
  'archive',
  'unarchive',
  'new-task',
  'new-worktree',
  'switch-model',
] as const
type Operation = (typeof operations)[number]
type Action = Operation | PromptId | 'new-prompt'
type Row = { at: number; session: string | null; action: Action }
type Source = { turn: string; taskType: string | null } | { notification: string }
type Pending = {
  session: string
  predicted: string
  candidates: string[]
  adopted: boolean
  ticket?: { pick?: string }
}
type Sink = (file: 'actions' | 'action-predictions' | 'status-markers', row: object) => void
const limit = 200

function restore(text: string) {
  const rows: Row[] = []
  for (const line of text.split('\n')) {
    try {
      if (!line) continue
      const { at, session, action } = JSON.parse(line)
      if (
        !Number.isSafeInteger(at) ||
        at < 0 ||
        (session !== null &&
          (typeof session !== 'string' ||
            !/^[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12}$/i.test(session)))
      )
        continue
      if (
        typeof action === 'string' &&
        (action === 'new-prompt' || isPromptId(action) || operations.some((id) => id === action))
      )
        rows.push({ at, session, action: action as Action })
    } catch {
      // A partial append must not hide the rest of the journal.
    }
  }
  return rows.slice(-limit)
}

export function createActionJournal(text = '', write: Sink = () => {}) {
  const rows = restore(text)
  const pending = new Map<string, Pending>()
  const now = () => Math.floor(Date.now() / 1000)
  function log(file: Parameters<Sink>[0], row: object) {
    try {
      write(file, row)
    } catch {
      /* History is optional, even after a successful mutation. */
    }
  }
  const markers = createMarkerJournal((row) => log('status-markers', row), now)
  function resolve(session: string, action: Action, observed = false) {
    for (const [prediction, p] of pending) {
      if (p.session !== session || (observed && p.predicted !== 'open-pr')) continue
      const hit =
        p.predicted === action || (p.predicted === 'other' && !p.candidates.includes(action))
      if (
        !hit &&
        action !== 'new-prompt' &&
        !isPromptId(action) &&
        !(action === 'land' && p.predicted === 'open-pr')
      )
        continue
      pending.delete(prediction)
      if (p.ticket) delete p.ticket.pick
      log('action-predictions', {
        type: 'resolution',
        prediction,
        at: now(),
        outcome: hit ? 'hit' : 'miss',
        action,
        adopted: p.adopted,
      })
    }
  }
  return {
    verdict: markers.verdict,
    serialize: () => rows.map((row) => JSON.stringify(row)).join('\n') + '\n',
    recent: () => rows.map((r) => r.action),
    latest: (session: string) => rows.findLast((r) => r.session === session),
    record(session: string | null, action: Action) {
      if (session) markers.resolve(session, action)
      if (!suggestions.state.enabled) return
      const row = { at: now(), session, action }
      rows.push(row)
      if (rows.length > limit) rows.shift()
      log('actions', row)
      if (session) resolve(session, action)
    },
    predict(session: string, answer: EvalAnswer | undefined, source: Source) {
      if (!suggestions.state.enabled || answer?.type !== 'choice') return
      const id = crypto.randomUUID()
      const { choice: predicted, probabilities } = answer
      const candidates = Object.keys(probabilities).sort()
      log('action-predictions', {
        type: 'prediction',
        id,
        at: now(),
        session,
        ...source,
        predicted,
        probabilities,
        candidates,
      })
      if ('notification' in source && predicted === 'ignore') return
      pending.set(id, { session, predicted, candidates, adopted: false })
      return id
    },
    adopt(id?: string) {
      const prediction = id && pending.get(id)
      if (prediction) prediction.adopted = true
    },
    attach(id: string | undefined, ticket: { pick?: string }) {
      const prediction = id && pending.get(id)
      if (prediction) prediction.ticket = ticket
    },
    observeOpenPR(session: string) {
      if (suggestions.state.enabled) resolve(session, 'open-pr', true)
    },
  }
}

type Journal = ReturnType<typeof createActionJournal>
let desktop: Journal | undefined
export function installActionJournal(journal: Journal) {
  desktop = journal
}
const isolated = new WeakMap<WakuClient, Journal>()
export function actionJournal(client: WakuClient) {
  if (desktop) return desktop
  let journal = isolated.get(client)
  if (!journal) isolated.set(client, (journal = createActionJournal()))
  return journal
}
export function recordOperation(
  client: WakuClient,
  task: Pick<AgentSession, 'id' | 'incognito'> | null | undefined,
  action: Operation,
) {
  if (!task?.incognito) actionJournal(client).record(task?.id ?? null, action)
}
