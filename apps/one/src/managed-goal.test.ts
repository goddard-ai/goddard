import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { suggestions } from './suggestion-settings'
import { newTask } from './new-task'
import { createFollowUpStore } from './follow-up-store'
import {
  evaluationState,
  goalDecision,
  settledGoal,
  settleManagedGoal,
  managedGoalPrompt,
} from './managed-goal'

function taskFixture() {
  return {
    ...newTask('project'),
    thread_goal: {
      managedId: 'goal',
      objective: 'ship',
      status: 'active',
      managedSinceMessage: 1,
      tokensUsed: 0,
      timeUsedSeconds: 0,
    },
    turns: [{ id: 'turn', status: 'completed' }],
    messages: [
      { content: 'previous', role: 'user', turn_id: 'before' },
      { role: 'assistant', content: 'progress', turn_id: 'turn' },
    ],
  } as unknown as AgentSession
}
function fixture() {
  const task = taskFixture()
  const state = {
    task,
    claim: true,
    configured: true,
    choice: 'continue',
    active: true,
    onEvaluate: () => {},
    onObserve: () => {},
  }
  const calls: any[] = []
  const client = {
    connected: true,
    async request(command: any, id?: string, runtime?: string) {
      calls.push({ command, id, runtime })
      switch (command.type) {
        case 'getSettings':
          return {
            type: 'settings',
            settings: {
              eval: { provider: 'typeSafe' },
              inference: { typeSafe: { credentialConfigured: state.configured } },
            },
          }
        case 'claimManagedGoalTurn':
          return { type: 'managedGoalTurnClaimed', claimed: state.claim }
        case 'evaluate':
          if (command.feature === 'turn-status')
            return {
              type: 'evaluation',
              evaluation: {
                answers: {
                  ending: {
                    type: 'choice',
                    choice: 'awaiting-input',
                    probabilities: { 'awaiting-input': 0.8 },
                  },
                  'awaiting-input-kind': {
                    type: 'choice',
                    choice: 'decision',
                    probabilities: { decision: 0.7 },
                  },
                },
              },
            }
          state.onEvaluate()
          return {
            type: 'evaluation',
            evaluation: {
              answers: { next: { type: 'choice', choice: state.choice, confidence: 0.92 } },
            },
          }
        case 'hydrateSession':
          return { type: 'session', session: state.task }
        case 'saveTaskState':
          state.task = command.sessions[0]
          return { type: 'taskStateSaved', sessions: [state.task] }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: 'r' }
        case 'promptWithConfiguration':
          return { type: 'ack' }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  const run = () =>
    settleManagedGoal(
      client,
      task,
      () => state.active,
      async () => {},
      async () => state.onObserve(),
    )
  return { state, run, client, calls, task }
}

test('managed goals apply the Rust confidence floors and pause for user input', () => {
  for (const [choice, threshold, result] of [
    ['complete', 0.7, 'complete'],
    ['continue', 0.65, 'active'],
    ['blocked', 0.5, 'blocked'],
  ] as const) {
    const answer = { type: 'choice' as const, choice, probabilities: {}, confidence: threshold }
    expect(goalDecision(answer)).toBe(result)
    expect(goalDecision({ ...answer, confidence: threshold - 0.001 })).toBe('paused')
  }
  expect(
    goalDecision({ type: 'choice', choice: 'needs_input', confidence: 1, probabilities: {} }),
  ).toBe('paused')
  expect(goalDecision()).toBe('paused')
})

test('only recent work after the goal boundary reaches evaluation', () => {
  const task = taskFixture()
  task.messages.push(
    ...Array.from({ length: 42 }, (_, index) => ({ ...task.messages[1]!, content: String(index) })),
  )
  task.messages.at(-1)!.content = '🌱'.repeat(4010)
  task.transcript_blocks = ['before', 'turn'].map((turn_id) => ({
    turn_id,
    after_message: 0,
    content: {
      kind: 'activities',
      data: [
        { title: turn_id, detail: 'd'.repeat(280), output: 'omit' + 'o'.repeat(500) },
        { title: 'compact', title_i18n: { key: 'activity.compact' } },
      ],
    },
  })) as AgentSession['transcript_blocks']
  const data = evaluationState(task, settledGoal(task)!)
  expect(data.conversation).toHaveLength(40)
  expect(data.conversation[0]?.text).toBe('2')
  expect(data.conversation.at(-1)?.text).toBe('🌱'.repeat(4000))
  expect(data.activities).toHaveLength(1)
  expect(data.activities[0]).toMatchObject({
    title: 'turn',
    detail: 'd'.repeat(250),
    output: 'o'.repeat(500),
  })
})

test('claim precedes evaluation and one hidden continuation uses the owning runtime', async () => {
  const { calls, task, state, run } = fixture()
  expect(await run()).toBe(true)
  expect(calls[1]).toMatchObject({
    id: task.id,
    command: { type: 'claimManagedGoalTurn', goalId: 'goal', turnId: 'turn' },
  })
  expect(calls[2]).toMatchObject({
    id: task.id,
    command: { type: 'evaluate', feature: 'managed-goal' },
  })
  expect(calls.at(-1)).toMatchObject({
    id: task.id,
    runtime: 'r',
    command: {
      type: 'promptWithConfiguration',
      hidden: true,
      prompt: managedGoalPrompt('ship', true),
    },
  })
  expect(settledGoal(state.task)).toBeNull()
})

test('unavailable evaluator, failed turns and the 20-turn cap pause without spending', async () => {
  for (const reason of ['config', 'failed', 'cap']) {
    const { state, task, calls, run } = fixture()
    if (reason === 'config') state.configured = false
    if (reason === 'failed') task.turns[0]!.status = 'failed'
    if (reason === 'cap') {
      for (let i = 0; i < 20; i++) task.turns.push({ ...task.turns[0]!, id: String(i) })
      task.messages.push({ ...task.messages[1]!, turn_id: '19' })
    }
    await run()
    expect(state.task.thread_goal?.status).toBe('paused')
    expect(calls.some((c) => c.command.type === 'evaluate')).toBe(false)
  }
})

test('losing a claim or changing goal, turn, queue or connection discards the answer', async () => {
  for (const reason of ['claim', 'goal', 'turn', 'queued', 'host']) {
    const { state, task, calls, run } = fixture()
    if (reason === 'claim') state.claim = false
    state.onEvaluate = () => {
      if (reason === 'host') state.active = false
      if (reason === 'goal') state.task = { ...task, thread_goal: null }
      if (reason === 'turn') state.task = { ...task, turns: [{ ...task.turns[0]!, id: 'new' }] }
      if (reason === 'queued') state.task = { ...task, queued_messages: [{ id: 'user' } as any] }
    }
    expect(await run()).toBe(false)
    expect(calls.some((c) => c.command.type === 'saveTaskState')).toBe(false)
    if (reason === 'claim') expect(calls.some((c) => c.command.type === 'evaluate')).toBe(false)
  }
})

test('human input while attaching prevents the continuation', async () => {
  const { state, calls, run } = fixture()
  state.onObserve = () => {
    state.task.queued_messages = [{ id: 'human' } as any]
  }
  await run()
  expect(calls.some((c) => c.command.type === 'promptWithConfiguration')).toBe(false)
})

test('opening history never evaluates, observing a settle does', async () => {
  const { client, state, task, calls } = fixture()
  state.choice = 'complete'
  const queue = createFollowUpStore(
    () => {},
    async () => {},
    async () => {},
  )
  queue.setClient(client)
  await queue.refresh(task.id)
  expect(calls.map((c) => c.command.type)).toEqual(['hydrateSession'])
  state.task = { ...task, status: 'working' }
  await queue.refresh(task.id)
  state.task = task
  await queue.refresh(task.id)
  await Bun.sleep(0)
  expect(state.task.thread_goal?.status).toBe('complete')
  queue.setClient(null)
})

test('parked goal starts require the claim and yield to actual user input', async () => {
  for (const mode of ['claimed', 'lost', 'queued']) {
    const { task, state, run, calls } = fixture()
    const entry = {
      id: 'reminder',
      hidden: true,
      created_at: 1,
      content: managedGoalPrompt('ship', false),
    }
    task.queued_messages = [entry]
    if (mode === 'queued') task.queued_messages.push({ ...entry, id: 'human', hidden: false })
    state.claim = mode !== 'lost'
    expect(await run()).toBe(mode === 'claimed')
    expect(calls.some((c) => c.command.type === 'evaluate')).toBe(false)
    if (mode === 'claimed') {
      expect(state.task.queued_messages).toEqual([])
      expect(calls.at(-1).command).toMatchObject({
        type: 'promptWithConfiguration',
        hidden: true,
        messageId: entry.id,
        prompt: entry.content,
      })
    } else expect(calls.some((c) => c.command.type === 'saveTaskState')).toBe(false)
  }
})

test('a witnessed decision claims the managed turn and pauses before any hidden continuation', async () => {
  const enabled = suggestions.state.markers
  suggestions.state.markers = true
  const { client, task, state, calls } = fixture()
  const queue = createFollowUpStore(
    () => {},
    async () => {},
    async () => {},
  )
  try {
    queue.setClient(client)
    state.task = { ...task, status: 'working' }
    await queue.refresh(task.id)
    state.task = task
    await queue.refresh(task.id)
    await Bun.sleep(0)
    expect(state.task.thread_goal).toMatchObject({ status: 'paused', managedLastTurn: 'turn' })
    expect(calls.filter((c) => c.command.type === 'claimManagedGoalTurn')).toHaveLength(1)
    expect(
      calls.filter((c) => c.command.type === 'evaluate').map((c) => c.command.feature),
    ).toEqual(['turn-status'])
    expect(calls.some((c) => c.command.type === 'promptWithConfiguration')).toBe(false)
  } finally {
    queue.setClient(null)
    suggestions.state.markers = enabled
  }
})
