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
import { checkoutPublisher } from './git-suggestions'
import type { BranchSnapshot } from '@waku/client'
import {
  automaticAllowed,
  automaticActions,
  suggestions,
  importedSuggestions,
  createSuggestions,
} from './suggestion-settings'
import { suggestedPrompts } from './suggested-prompts'

function answer(choice: string, top: number, other: number): EvalAnswer {
  return { type: 'choice', choice, probabilities: { [choice]: top, other } }
}
function fixture(
  pick = 'run-tests',
  top = 0.8,
  afterEvaluation?: (task: AgentSession) => void,
  ahead = 1,
) {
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
      if (c.type === 'workspace' && c.operation.type === 'inspectGitPanel')
        return {
          type: 'workspace',
          result: { type: 'gitPanel', snapshot: { land_target: { ahead } } },
        }
      if (c.type === 'evaluate') {
        afterEvaluation?.(task)
        return {
          type: 'evaluation',
          evaluation: { answers: { nextAction: answer(pick, top, 1 - top) } },
        }
      }
      throw Error('Unexpected command')
    },
  } as unknown as WakuClient
  return { client, task, commands, settings }
}
beforeEach(() => suggestions.restore('test', importedSuggestions({}), null))
afterEach(() => {
  suggestions.restore(
    'test',
    importedSuggestions({ action_predictions_enabled: false, status_markers_enabled: false }),
    null,
  )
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
  expect(nextPrompt(answer('commit', 0.9, 0.1), criteria, true, [])).toBe('commit')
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

test('automatic action opt-ins are profile scoped, bounded, and separate from chip visibility', () => {
  const storageValues = new Map<string, string>()
  const storage = {
    getItem: (key: string) => storageValues.get(key) ?? null,
    setItem: (key: string, value: string) => {
      storageValues.set(key, value)
    },
  }
  const prefs = createSuggestions()
  const imported = importedSuggestions({
    automatic_suggested_actions: { commit: 99, sync: 95, push: 104, land: 70, 'run-tests': '95' },
  })
  expect(imported.automatic).toEqual({ push: 100, land: 80 })
  expect(automaticActions).toHaveLength(15)
  prefs.restore('a', imported, storage)
  expect(automaticAllowed(prefs.state, 'commit', 1)).toBe(false)
  expect(automaticAllowed(prefs.state, 'land', 0.8)).toBe(true)
  expect(automaticAllowed(prefs.state, 'land', 0.7999)).toBe(false)
  expect(automaticAllowed(prefs.state, 'push', NaN)).toBe(false)
  expect(automaticAllowed(prefs.state, 'push', Infinity)).toBe(false)
  prefs.setAutomatic(storage, 'run-tests', 95)
  prefs.toggle(storage, 'run-tests')
  expect(automaticAllowed(prefs.state, 'run-tests', 1)).toBe(false)
  prefs.restore('a', imported, storage)
  prefs.toggle(storage, 'run-tests')
  expect(automaticAllowed(prefs.state, 'run-tests', 0.95)).toBe(true)
  prefs.toggle(storage)
  expect(automaticAllowed(prefs.state, 'run-tests', 1)).toBe(false)
  prefs.toggle(storage)
  expect(
    prefs.setAutomatic(
      {
        ...storage,
        setItem() {
          throw Error()
        },
      },
      'land',
      null,
    ),
  ).toBe(false)
  expect(prefs.state.automatic.land).toBe(80)
  prefs.setAutomatic(storage, 'land', null)
  prefs.restore('a', imported, storage)
  expect(prefs.state.automatic.land).toBeUndefined()
  prefs.restore('b', imported, storage)
  expect(prefs.state.automatic.land).toBe(80)
  expect(prefs.state.automatic['run-tests']).toBeUndefined()
})

test('only a new confident suggestion can dispatch once, after rechecking the completed turn', async () => {
  const { client, task, commands } = fixture('run-tests', 0.95)
  suggestions.state.automatic = { 'run-tests': 95 }
  witnessTurn(client, task, true)
  const dispatched: string[] = []
  const send = (pick: string, turn: string) => {
    dispatched.push(pick + ':' + turn)
    return true
  }
  await Promise.all([
    claimPrediction(client, task.id, send),
    claimPrediction(client, task.id, send),
  ])
  await claimPrediction(client, task.id, send)
  expect(dispatched).toEqual(['run-tests:t'])
  expect(commands.map((c) => c.type)).toEqual([
    'getSettings',
    'hydrateSession',
    'evaluate',
    'hydrateSession',
  ])
  expect(predictionQueue(client)[task.id]).toBeUndefined()
})

test('declining dispatch keeps a manual chip without replay on remount or threshold edits', async () => {
  const { client, task } = fixture()
  suggestions.state.automatic = { 'run-tests': 80 }
  witnessTurn(client, task, true)
  let called = 0
  const decline = () => {
    called++
    return false
  }
  await claimPrediction(client, task.id, decline)
  suggestions.state.automatic = { 'run-tests': 90 }
  await claimPrediction(client, task.id, decline)
  expect(called).toBe(1)
  expect(predictionQueue(client)[task.id]?.pick).toBe('run-tests')
})

test('automatic actions fail closed on disabled, weak, private, stale, busy and queued results', async () => {
  for (const mode of [
    'disabled',
    'low',
    'private',
    'turn',
    'busy',
    'queued',
    'owner',
    'manual',
    'off',
    'changed',
    'template',
  ]) {
    const { client, task } = fixture('run-tests', 0.9, (t) => {
      if (mode === 'template')
        suggestedPrompts.state.overrides['run-tests'] = { prompt: 'different' }
      if (mode === 'disabled') suggestions.state.disabled = ['run-tests']
      if (mode === 'private') t.incognito = true
      if (mode === 'busy') t.status = 'working'
      if (mode === 'turn') t.turns[0]!.id = 'new'
      if (mode === 'queued') t.queued_messages = [{} as never]
      if (mode === 'owner') t.history_generation = 10
      if (mode === 'manual') recordPrompt(client, t.id)
      if (mode === 'off') suggestions.state.enabled = false
      if (mode === 'changed') suggestions.state.automatic = { 'run-tests': 81 }
    })
    suggestions.restore(
      'test',
      importedSuggestions({
        automatic_suggested_actions: { 'run-tests': mode === 'low' ? 95 : 80 },
      }),
      null,
    )
    witnessTurn(client, task, true)
    let called = false
    await claimPrediction(client, task.id, () => {
      called = true
      return true
    })
    expect({ mode, called }).toEqual({ mode, called: false })
  }
})
test('automatic push requires a stable checkout and commit stays manual', async () => {
  for (const mode of ['push', 'commit', 'moved', 'missing']) {
    const { client, task } = fixture(mode === 'commit' ? 'commit' : 'push', 0.96, () => {
      if (mode === 'moved') branch.publish({ current: 'other' } as BranchSnapshot)
    })
    const branch = checkoutPublisher(client, task.id, '/repo')
    if (mode !== 'missing') branch.publish({ current: 'topic' } as BranchSnapshot)
    suggestions.state.automatic = { push: 95 }
    witnessTurn(client, task, true)
    const calls: string[] = []
    await claimPrediction(client, task.id, (pick) => {
      calls.push(pick)
      return true
    })
    expect(calls).toEqual(mode === 'push' ? ['push'] : [])
  }
})

test('Land needs a worktree with unlanded commits and the selected completed turn', async () => {
  for (const ahead of [0, 1]) {
    const { client, task } = fixture('land', 0.99, undefined, ahead)
    task.workspace = { kind: 'worktree', name: 'branch', path: '/worktree', baseBranch: 'main' }
    const branch = checkoutPublisher(client, task.id, '/worktree')
    branch.publish({ current: 'branch' } as BranchSnapshot)
    suggestions.state.automatic = { land: 95 }
    witnessTurn(client, task, true)
    const calls: string[] = []
    await claimPrediction(client, task.id, (action, turn) => {
      calls.push(action + ':' + turn)
      return true
    })
    expect(calls).toEqual(ahead ? ['land:t'] : [])
  }
})

test('a later operation prevents automatic dispatch even for a witnessed completion', async () => {
  const { client, task } = fixture('run-tests', 0.95)
  suggestions.state.automatic = { 'run-tests': 95 }
  task.turns[0]!.completed_at = 1
  recordPrompt(client, task.id)
  witnessTurn(client, task, true)
  let sent = false
  await claimPrediction(client, task.id, () => (sent = true))
  expect(sent).toBe(false)
  expect(predictionQueue(client)[task.id]?.pick).toBe('run-tests')
})
