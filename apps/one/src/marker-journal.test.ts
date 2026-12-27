import { afterEach, beforeEach, expect, test } from 'bun:test'
import { createActionJournal } from './action-journal'
import { suggestions } from './suggestion-settings'
import { markerSignal, resetMarkerHistory } from './marker-journal'
import { statusVerdict, statusQuestions } from './turn-status'

const ending = { type: 'choice' as const, choice: 'complete', probabilities: { complete: 0.72 } }
const questions = statusQuestions({ response: '`secret check`', prompt: null })
const verdict = statusVerdict(
  {
    ending,
    'missing-verification-check': {
      type: 'choice',
      choice: 'check-1',
      probabilities: { 'check-1': 0.85 },
    },
  },
  questions,
)
function fixture() {
  const rows: object[] = []
  const journal = createActionJournal('', (file, row) => {
    if (file === 'status-markers') rows.push(row)
  })
  return { rows, journal }
}
const initial = {
  enabled: suggestions.state.enabled,
  markers: suggestions.state.markers,
  disabled: [...suggestions.state.disabled],
}
beforeEach(() => Object.assign(suggestions.state, { enabled: false, markers: true, disabled: [] }))
afterEach(() => Object.assign(suggestions.state, initial))
test('marker history resolves the first same-task action independently of prediction history', () => {
  const { rows, journal } = fixture()
  journal.verdict('s', 't', ending, verdict)
  expect(rows[0]).toMatchObject({
    type: 'verdict',
    session: 's',
    turn: 't',
    ending: { choice: 'complete', probability: 0.72 },
    cleared: { 'not-tested': 0.85 },
    suggested: ['run-tests'],
  })
  expect(JSON.stringify(rows)).not.toContain('secret check')
  journal.record('other', 'commit')
  journal.record('s', 'run-tests')
  journal.record('s', 'push')
  expect(rows).toHaveLength(2)
  expect(rows[1]).toMatchObject({
    type: 'resolution',
    verdict: (rows[0] as { id: string }).id,
    signal: 'confirmed',
    adopted: true,
    action: 'run-tests',
  })
  expect(journal.recent()).toEqual([])
})
test('superseded verdicts, disabled offers and experiment resets preserve the actual decision', () => {
  const { rows, journal } = fixture()
  journal.verdict('s', 'a', ending, verdict)
  suggestions.state.disabled = ['run-tests']
  journal.verdict('s', 'b', ending, verdict)
  expect(rows[1]).toMatchObject({ cleared: { complete: 0.72 }, suggested: [] })
  expect(rows[2]).toMatchObject({ signal: 'superseded', verdict: (rows[0] as { id: string }).id })
  journal.record('s', 'revert')
  expect(rows[3]).toMatchObject({ signal: 'contradicted', adopted: false })
  journal.verdict('s', 'c', undefined, statusVerdict({}, questions))
  expect(rows[4]).toMatchObject({ ending: null, cleared: {}, suggested: [] })
  resetMarkerHistory()
  journal.record('s', 'archive')
  suggestions.state.markers = false
  journal.verdict('s', 'd', ending, verdict)
  expect(rows).toHaveLength(5)
})
test('contradiction outranks confirmation and adjacent actions remain observations', () => {
  expect(markerSignal(['complete', 'blocked'], 'push')).toBe('contradicted')
  expect(markerSignal(['decision'], 'you-decide')).toBe('confirmed')
  expect(markerSignal(['needs-continuation'], 'keep-going')).toBe('confirmed')
  expect(markerSignal(['errors-remain'], 'fix-ci')).toBe('confirmed')
  expect(markerSignal(['bug-identified'], 'fix-bug')).toBe('confirmed')
  expect(markerSignal(['proposed'], 'make-it-happen')).toBe('confirmed')
  expect(markerSignal(['partial'], 'new-prompt')).toBe('observed')
})
