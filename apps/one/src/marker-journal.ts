import type { EvalAnswer } from '@waku/client'
import { suggestions } from './suggestion-settings'
import type { statusVerdict } from './turn-status'
type Pending = { id: string; markers: string[]; suggested: string[] }

export function markerSignal(markers: readonly string[], action: string) {
  let confirmed = false
  for (const marker of markers) {
    if (['complete', 'answered', 'nothing-to-do'].includes(marker)) {
      if (
        [
          'revert',
          'fix-errors',
          'keep-going',
          'proceed',
          'make-it-happen',
          'you-decide',
          'implement-plan',
          'diagnose',
          'address-review',
          'fix-ci',
        ].includes(action)
      )
        return 'contradicted'
      if (
        [
          'commit',
          'push',
          'land',
          'archive',
          'new-prompt',
          'new-task',
          'new-worktree',
          'whats-next',
        ].includes(action)
      )
        confirmed = true
    } else if (['failed', 'blocked', 'errors-remain', 'errors-need-help'].includes(marker)) {
      if (['commit', 'push', 'land'].includes(action)) return 'contradicted'
      if (
        ['fix-errors', 'keep-going', 'revert', 'new-prompt', 'diagnose', 'fix-ci'].includes(action)
      )
        confirmed = true
    } else if (
      ['awaiting-input', 'go-ahead', 'decision', 'details', 'action-needed', 'aligned'].includes(
        marker,
      )
    ) {
      if (
        [
          'new-prompt',
          'proceed',
          'make-it-happen',
          'keep-going',
          'you-decide',
          'implement-plan',
          'whats-next',
          'address-review',
          'fix-ci',
          'done',
        ].includes(action)
      )
        confirmed = true
    } else if (
      (['partial', 'needs-continuation'].includes(marker) && action === 'keep-going') ||
      (marker === 'proposed' && action === 'make-it-happen') ||
      (marker === 'bug-identified' && action === 'fix-bug') ||
      (marker === 'not-tested' && action === 'run-tests')
    )
      confirmed = true
  }
  return confirmed ? 'confirmed' : 'observed'
}

let generation = 0
export function resetMarkerHistory() {
  generation++
}
export function createMarkerJournal(write: (row: object) => void, now: () => number) {
  let epoch = generation
  const pending = new Map<string, Pending>()
  function enabled() {
    if (epoch !== generation) {
      epoch = generation
      pending.clear()
    }
    return suggestions.state.markers
  }
  return {
    verdict(
      session: string,
      turn: string,
      answer: EvalAnswer | undefined,
      result: ReturnType<typeof statusVerdict>,
    ) {
      if (!enabled()) return
      const disabled = suggestions.state.disabled
      const markers = disabled.includes('run-tests') ? result.withoutCheck : result.visible
      const cleared = Object.fromEntries(markers.map((m) => [m.id, m.score]))
      const suggested = result.action && !disabled.includes(result.action) ? [result.action] : []
      const ending =
        answer?.type === 'choice'
          ? { choice: answer.choice, probability: answer.probabilities[answer.choice] ?? 0 }
          : null
      const id = crypto.randomUUID()
      write({ type: 'verdict', id, at: now(), session, turn, ending, cleared, suggested })
      const previous = pending.get(session)
      pending.set(session, { id, markers: Object.keys(cleared), suggested })
      if (previous)
        write({ type: 'resolution', verdict: previous.id, at: now(), signal: 'superseded' })
    },
    resolve(session: string, action: string) {
      if (!enabled()) return
      const previous = pending.get(session)
      if (!previous) return
      pending.delete(session)
      write({
        type: 'resolution',
        verdict: previous.id,
        at: now(),
        action,
        adopted: previous.suggested.includes(action),
        signal: markerSignal(previous.markers, action),
      })
    },
  }
}
