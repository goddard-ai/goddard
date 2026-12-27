import { actionEnabled, importedSuggestions } from './suggestion-settings'
import type { AgentSession, WakuClient } from '@waku/client'
import { expect, test } from 'bun:test'
import { beginGitOperation } from './git-operation'
import { landCandidate, watchLandSuggestion } from './land-suggestion'
import type { SavedTranscript } from './transcript-data'

function landSuggestionsEnabled(raw: Parameters<typeof importedSuggestions>[0]) {
  const choices = importedSuggestions(raw)
  return actionEnabled(choices, 'land')
}

const task = {
  id: 'task',
  status: 'idle',
  workspace: { kind: 'worktree', path: '/topic', baseBranch: 'main' },
  turns: [{ id: 'last', turn_count: 6, status: 'completed', checkpoint: { status: 'ready' } }],
} as AgentSession

test('Land honors the desktop prediction switch and disabled action list', () => {
  expect(landSuggestionsEnabled({})).toBe(true)
  expect(landSuggestionsEnabled({ action_predictions_enabled: false })).toBe(false)
  expect(landSuggestionsEnabled({ disabled_suggested_actions: ['commit', 'land'] })).toBe(false)
  expect(landSuggestionsEnabled({ disabled_suggested_actions: ['commit'] })).toBe(true)
})

test('Land requires the latest completed checkpoint of the selected worktree', () => {
  const expected = {
    turn: 'last',
    operation: {
      type: 'inspectTurnLand' as const,
      session_id: 'task',
      cwd: '/topic',
      base: 'main',
      turn_count: 6,
    },
  }
  expect(landCandidate(task)).toEqual(expected)
  const compact = { ...task, turns: [] }
  const window = { sessionId: task.id, turns: task.turns }
  expect(landCandidate(compact, task)).toEqual(expected)
  expect(landCandidate(compact, undefined, { kind: 'window', window } as SavedTranscript)).toEqual(
    expected,
  )
  for (const mismatch of [{ hasMoreAfter: true }, { sessionId: 'other' }])
    expect(
      landCandidate(compact, undefined, {
        kind: 'window',
        window: { ...window, ...mismatch },
      } as SavedTranscript),
    ).toBeNull()
  for (const change of [
    { workspace: null },
    { planning: {} },
    { archived_at: 1 },
    { status: 'working' },
    { workspace: { ...task.workspace, adoptedBy: 'other' } },
    { turns: [...task.turns, { status: 'interrupted' }] },
    { turns: [{ ...task.turns[0], checkpoint: null }] },
  ])
    expect(landCandidate({ ...task, ...change } as AgentSession)).toBeNull()
  expect(landCandidate(task, { ...task, status: 'waiting' })).toBeNull()
})

function fixture() {
  const requests: Array<(value: boolean) => void> = []
  const listeners = new Set<(state: string) => void>()
  const client = {
    connected: true,
    landingQueueAvailable: false,
    subscribeLandingQueue() {
      return () => {}
    },
    subscribeConnectionState(listener: (state: string) => void) {
      listeners.add(listener)
      listener('connected')
      return () => listeners.delete(listener)
    },
    request(command: unknown) {
      expect(command).toEqual({ type: 'workspace', operation: landCandidate(task)!.operation })
      return new Promise((resolve) =>
        requests.push((value) => resolve({ type: 'workspace', result: { type: 'bool', value } })),
      )
    },
  }
  let offer: (() => boolean) | null = null
  const stop = watchLandSuggestion(
    client as unknown as WakuClient,
    'east/topic',
    landCandidate(task)!,
    (current) => {
      offer = current
    },
  )
  return {
    stop,
    requests,
    offer: () => offer,
    connect(connected: boolean) {
      client.connected = connected
      for (const listener of listeners) listener(connected ? 'connected' : 'disconnected')
    },
  }
}

test('a checkout operation drops stale inspections, then rechecks availability', async () => {
  const f = fixture()
  try {
    const release = beginGitOperation('east/topic')!
    release()
    f.requests[1]!(false)
    f.requests[0]!(true)
    await Promise.resolve()
    expect(f.offer()).toBeNull()
    beginGitOperation('east/topic')!()
    f.requests[2]!(true)
    await Promise.resolve()
    const click = f.offer()!
    expect(click()).toBe(true)
    beginGitOperation('west/topic')!()
    expect(click()).toBe(true)
    beginGitOperation('east/topic')!()
    expect(click()).toBe(false)
    expect(f.offer()).toBeNull()
  } finally {
    f.stop()
  }
})

test('disconnect, reconnect and leaving a task invalidate its Land action', async () => {
  const f = fixture()
  f.requests[0]!(true)
  await Promise.resolve()
  const click = f.offer()!
  f.connect(false)
  f.connect(true)
  expect(click()).toBe(false)
  f.stop()
  f.requests[1]!(true)
  await Promise.resolve()
  expect(f.offer()).toBeNull()
})
