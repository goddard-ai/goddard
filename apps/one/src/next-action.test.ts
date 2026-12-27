import { expect, test, afterEach, beforeEach } from 'bun:test'
import type { AgentSession, Command, EvalAnswer, WakuClient } from '@waku/client'
import {
  claimPrediction,
  forgetPredictions,
  nextPrompt,
  nextQuestions,
  predictionQueue,
  recordPrompt,
  witnessTurn,
} from './next-action'
import { suggestions, importedSuggestions, createSuggestions } from './suggestion-settings'
import { suggestedPrompts } from './suggested-prompts'

function answer(choice: string, top: number, other: number): EvalAnswer {
  return { type: 'choice', choice, probabilities: { [choice]: top, other } }
}
function fixture() {
  const task = {
    id: 's',
    status: 'idle',
    provider: 'codex',
    turns: [
      {
        id: 't',
        status: 'completed',
        checkpoint: { files: [{ path: 'example.ts', additions: 3, deletions: 1 }] },
      },
    ],
    transcript_blocks: [],
    messages: [],
  } as unknown as AgentSession
  const settings = {
    eval: { provider: 'typeSafe' },
    inference: { typeSafe: { credentialConfigured: true } },
  }
  const commands: Command[] = []
  const client = {
    connected: true,
    async request(c: Command) {
      commands.push(c)
      if (c.type === 'getSettings') return { type: 'settings', settings }
      if (c.type === 'hydrateSession') return { type: 'session', session: task }
      if (c.type === 'evaluate')
        return {
          type: 'evaluation',
          evaluation: { answers: { nextAction: answer('run-tests', 0.8, 0.2) } },
        }
      throw Error('Unexpected command')
    },
  } as unknown as WakuClient
  return { client, task, commands, settings }
}
beforeEach(() => suggestions.restore('test', importedSuggestions({}), null))
afterEach(() => {
  suggestions.restore('test', importedSuggestions({ action_predictions_enabled: false }), null)
  suggestedPrompts.restore('test', {}, null)
})
test('move fast relaxes probability and margin for momentum prompts only', () => {
  const criteria = { 'run-tests': '', 'review-changes': '', commit: '' }
  expect(nextPrompt(answer('run-tests', 0.5, 0.35), criteria, false, [])).toBe('run-tests')
  expect(nextPrompt(answer('run-tests', 0.49, 0.1), criteria, false, [])).toBeUndefined()
  expect(nextPrompt(answer('run-tests', 0.6, 0.5), criteria, false, [])).toBeUndefined()
  expect(nextPrompt(answer('run-tests', 0.4, 0.34), criteria, true, [])).toBe('run-tests')
  expect(nextPrompt(answer('review-changes', 0.4, 0.34), criteria, true, [])).toBeUndefined()
  expect(nextPrompt(answer('run-tests', 0.9, 0.1), criteria, true, ['run-tests'])).toBeUndefined()
  expect(nextPrompt(answer('commit', 0.9, 0.1), criteria, true, [])).toBeUndefined()
  expect(nextPrompt(answer('open-pr', 0.9, 0.1), criteria, true, [])).toBeUndefined()
})
test('only the chosen composer starts evaluation and only once for a witnessed turn', async () => {
  const { client, task, commands } = fixture()
  witnessTurn(client, task, false)
  await claimPrediction(client, task.id)
  expect(commands).toHaveLength(0)
  recordPrompt(client, 'other')
  witnessTurn(client, task, true)
  expect(commands).toHaveLength(0)
  await Promise.all([claimPrediction(client, task.id), claimPrediction(client, task.id)])
  expect(commands.map((c) => c.type)).toEqual(['getSettings', 'hydrateSession', 'evaluate'])
  expect(commands[2]).toMatchObject({
    type: 'evaluate',
    feature: 'next-action',
    state: { recentActions: ['new-prompt'] },
  })
  expect(predictionQueue(client)[task.id]?.pick).toBe('run-tests')
  recordPrompt(client, task.id, 'run-tests')
  expect(predictionQueue(client)[task.id]).toBeUndefined()
})
test('retired clients, superseding turns and missing credentials cannot publish predictions', async () => {
  for (const event of ['disconnect', 'busy', 'turn', 'credentials', 'disabled']) {
    const { client, task, commands, settings } = fixture()
    witnessTurn(client, task, true)
    if (event === 'credentials') settings.inference.typeSafe.credentialConfigured = false
    const done = claimPrediction(client, task.id)
    if (event === 'disconnect') forgetPredictions(client)
    if (event === 'disabled') suggestions.state.enabled = false
    if (event === 'busy') witnessTurn(client, { ...task, status: 'working' }, false)
    if (event === 'turn') task.turns[0]!.id = 'replacement'
    await done
    expect(commands.some((c) => c.type === 'evaluate')).toBe(false)
    expect(predictionQueue(client)[task.id]?.pick).toBeUndefined()
  }
})
test('planning, private and queued tasks do not receive generic chips', () => {
  const { client, task } = fixture()
  for (const patch of [
    { planning: {} },
    { incognito: true },
    { queued_messages: [{}] },
    { boss_managed: true },
    { archived_at: 1 },
  ]) {
    witnessTurn(client, { ...task, ...patch } as AgentSession, true)
    expect(predictionQueue(client)[task.id]).toBeUndefined()
  }
})
test('candidate descriptions use conditions, never custom sent text', () => {
  const { task } = fixture()
  suggestedPrompts.restore(
    'test',
    { 'run-tests': { condition: 'Tests needed', prompt: '/land' } },
    null,
  )
  task.workspace = { kind: 'worktree', name: 'work', path: '/work', baseBranch: 'main' }
  const questions = nextQuestions(task, 't', true, 0)
  expect(questions.nextAction.criteria['run-tests']).toBe('Tests needed')
  expect(JSON.stringify(questions)).not.toContain('/land')
  expect(questions.nextAction.criteria.land).toBeUndefined()
  task.turns[0]!.checkpoint!.files = []
  const clean = nextQuestions(task, 't', false, 2)
  expect(clean.nextAction.criteria.land).toBeDefined()
  expect(clean.nextAction.criteria['run-tests']).toBeUndefined()
})
test('the move fast setting survives restart and master toggles', () => {
  const prefs = createSuggestions()
  let value: string | null = null
  const storage = {
    getItem: () => value,
    setItem: (_key: string, next: string) => {
      value = next
    },
  }
  prefs.restore('profile', importedSuggestions({}), storage)
  prefs.toggle(storage, 'fast')
  prefs.toggle(storage)
  prefs.restore('profile', importedSuggestions({}), storage)
  expect(prefs.state.fast).toBe(true)
  expect(prefs.state.enabled).toBe(false)
})
