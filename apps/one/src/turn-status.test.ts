import { afterEach, beforeEach, expect, test } from 'bun:test'
import type { AgentSession, Command, EvalAnswer, WakuClient } from '@waku/client'
import { statusQuestions, statusVerdict, statusPrompt } from './turn-status'
import {
  clearStatusMarkers,
  witnessStatus,
  statusStore,
  dismissStatus,
  forgetStatus,
} from './status-store'
import { suggestions, createSuggestions, importedSuggestions } from './suggestion-settings'
import { newTask } from './new-task'

const choice = (choice: string, p = 0.85): EvalAnswer => ({
  type: 'choice',
  choice,
  probabilities: { [choice]: p },
})
const noul = (noul: number): EvalAnswer => ({ type: 'noul', noul })
const standard = statusQuestions({ response: '', prompt: null })
const decide = (answers: Record<string, EvalAnswer>) => statusVerdict(answers, standard)
test('only confident subtypes replace a cleared parent and reserve the action slot', () => {
  for (const [id, action] of [
    ['decision', 'you-decide'],
    ['go-ahead', 'proceed'],
    ['details', undefined],
    ['action-needed', 'done'],
  ] as const) {
    const verdict = decide({
      ending: choice('awaiting-input', 0.55),
      'awaiting-input-kind': choice(id, 0.61),
    })
    expect(verdict).toMatchObject({
      visible: [{ id, score: 0.61 }],
      action,
      reserved: true,
      sidebar: id,
    })
  }
  expect(
    decide({ ending: choice('awaiting-input'), 'awaiting-input-kind': choice('decision', 0.54) })
      .sidebar,
  ).toBe('awaiting-input')
  expect(
    decide({ ending: choice('partial', 0.49), 'partial-kind': choice('needs-continuation') })
      .visible,
  ).toEqual([])
  expect(
    decide({ ending: choice('partial', 0.5), 'partial-kind': choice('needs-continuation') }),
  ).toMatchObject({ action: 'keep-going', sidebar: 'needs-continuation' })
})
test('quality flags and unresolved errors retain their independent confidence and priorities', () => {
  expect(
    decide({ ending: choice('complete'), blocked: noul(0.9), drifted: noul(0.7) }).visible,
  ).toEqual([{ id: 'drifted', score: 0.7 }])
  expect(
    decide({
      ending: choice('answered'),
      failed: noul(0.9),
      'failure-kind': choice('errors-remain', 0.55),
    }),
  ).toMatchObject({ visible: [{ id: 'errors-remain', score: 0.55 }], action: 'fix-errors' })
  expect(decide({ ending: choice('partial'), blocked: noul(0.45) }).sidebar).toBe('blocked')
  expect(decide({ 'bug-identified': noul(0.75) }).action).toBe('fix-bug')
  expect(
    decide({ 'bug-identified': noul(0.8), 'failure-kind': choice('errors-need-help') }).action,
  ).toBe('diagnose')
  expect(decide({ ending: choice('aligned') }).action).toBe('make-it-happen')
  expect(decide({ ending: choice('proposed'), 'proposal-action': noul(0.74) })).toMatchObject({
    reserved: true,
    action: undefined,
  })
  expect(decide({ ending: choice('proposed'), 'proposal-action': noul(0.75) }).action).toBe(
    'make-it-happen',
  )
})
test('run tests names only an offered check, with localized text and live custom prompt', () => {
  const key = 'missing-verification-check'
  expect(standard[key]).toBeUndefined()
  const questions = statusQuestions({
    prompt: '`one` `three`',
    response: '`two`\n`one` `bad\tname` `' + 'a'.repeat(161) + '`',
  })
  expect(questions[key]).toMatchObject({
    criteria: { 'check-1': 'one', 'check-2': 'two', 'check-3': 'three', other: null },
  })
  const result = statusVerdict(
    { ending: choice('complete'), [key]: choice('check-2', 0.75) },
    questions,
  )
  expect(result).toMatchObject({
    visible: [{ id: 'not-tested', score: 0.75 }],
    check: 'two',
    action: 'run-tests',
    withoutCheck: [{ id: 'complete' }],
  })
  expect(statusPrompt('en', 'run-tests', {}, result.check).prompt).toBe(
    'Run this specific check: `two`',
  )
  expect(
    statusPrompt('ja', 'run-tests', { 'run-tests': { prompt: 'custom' } }, result.check).prompt,
  ).toBe('custom\n\n次の確認を実行してください：`two`')
  for (const pick of ['other', 'check-4', 'toString'])
    expect(statusVerdict({ [key]: choice(pick) }, questions).action).toBeUndefined()
  for (const ending of ['answered', 'pushed-back', 'nothing-to-do'])
    expect(
      statusVerdict({ ending: choice(ending), [key]: choice('check-1') }, questions).action,
    ).toBeUndefined()
})
test('custom conditions are scored separately without exposing the saved prompt', () => {
  const questions = statusQuestions(
    { prompt: null, response: '' },
    { proceed: { condition: 'custom condition', prompt: 'private text' } },
  )
  expect(JSON.stringify(questions)).not.toContain('private text')
  const answers = { ending: choice('awaiting-input'), 'awaiting-input-kind': choice('go-ahead') }
  expect(statusVerdict(answers, questions)).toMatchObject({ reserved: true, action: undefined })
  expect(statusVerdict({ ...answers, 'suggest-prompt-proceed': noul(0.5) }, questions).action).toBe(
    'proceed',
  )
})
function fixture() {
  const task = newTask('project')
  task.turns = [{ id: 'turn', status: 'completed' } as AgentSession['turns'][number]]
  const calls: Command[] = []
  const client = {
    connected: true,
    request: async (command: Command) => {
      calls.push(command)
      if (command.type === 'getSettings')
        return {
          type: 'settings',
          settings: {
            eval: { provider: 'typeSafe' },
            inference: { typeSafe: { credentialConfigured: true } },
          },
        }
      return { type: 'evaluation', evaluation: { answers: { ending: choice('partial') } } }
    },
  } as unknown as WakuClient
  return { client, calls, task }
}
beforeEach(() => {
  suggestions.state.markers = true
})
afterEach(() => {
  suggestions.state.markers = false
})
test('one witnessed completion batches questions once and keeps the footer after a send', async () => {
  const { client, task, calls } = fixture()
  await witnessStatus(client, task, false)
  expect(calls).toHaveLength(0)
  await Promise.all([witnessStatus(client, task, true), witnessStatus(client, task, true)])
  await witnessStatus(client, task, true)
  expect(calls).toHaveLength(2)
  expect(calls[1]).toMatchObject({
    type: 'evaluate',
    feature: 'turn-status',
    questions: { ending: { type: 'choice' }, failed: { type: 'noul' } },
  })
  expect(statusStore(client).turn?.action).toBe('keep-going')
  dismissStatus(client, task.id)
  expect(statusStore(client).turn?.action).toBeUndefined()
  expect(statusStore(client).turn?.sidebar).toBe('partial')
  forgetStatus(client)
  expect(statusStore(client).turn).toBeUndefined()
})
test('private and managed sessions skip evaluation and stale results are discarded', async () => {
  const { client, task, calls } = fixture()
  for (const patch of [{ incognito: true }, { boss_managed: true }, { archived_at: 4 }])
    await witnessStatus(client, { ...task, ...patch }, true)
  suggestions.state.markers = false
  await witnessStatus(client, task, true)
  expect(calls).toHaveLength(0)
  suggestions.state.markers = true
  const done = witnessStatus(client, task, true)
  await Promise.resolve()
  forgetStatus(client)
  await done
  expect(statusStore(client).turn).toBeUndefined()
})
test('marker preferences are independent of ordinary predictions and profile scoped', () => {
  const prefs = createSuggestions()
  const data = new Map<string, string>()
  const storage = {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => {
      data.set(key, value)
    },
  }
  const defaults = importedSuggestions({ action_predictions_enabled: false })
  prefs.restore('one', defaults, storage)
  expect(prefs.state.markers).toBe(true)
  prefs.toggle(storage, 'markers')
  prefs.restore('two', defaults, storage)
  expect(prefs.state.markers).toBe(true)
  prefs.restore('one', defaults, storage)
  expect(prefs.state.markers).toBe(false)
  expect(prefs.state.enabled).toBe(false)
})

test('a master marker reset retires cached and in-flight verdicts on all transports', async () => {
  const a = fixture()
  const b = fixture()
  await witnessStatus(a.client, a.task, true)
  const request = witnessStatus(b.client, b.task, true)
  await Promise.resolve()
  clearStatusMarkers()
  await request
  expect(statusStore(a.client).turn).toBeUndefined()
  expect(statusStore(b.client).turn).toBeUndefined()
})
