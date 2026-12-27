import { expect, test } from 'bun:test'
import type { AgentSession, SequencedEvent } from '@waku/client'
import { observeWait, waitDeadline, type CompactionWait } from './compaction-wait'
import { workingLabel, workingRow } from './transcript-tail'

const session = {
  provider: 'codex',
  model: 'first',
  context_usage: { tokens: 85000, window: 100000 },
  turns: [],
} as unknown as AgentSession
function apply(
  previous: CompactionWait | undefined,
  kind: string,
  payload: unknown,
  at: number,
  current = session,
) {
  return observeWait(
    previous,
    current,
    { runtimeId: 'r', epoch: 'a', event: { kind, payload } } as SequencedEvent,
    at,
  )
}
function submitted(previous?: CompactionWait, id = 't', at = 0, current = session) {
  return apply(previous, 'promptSubmitted', { turnId: id, message: 'go' }, at, current)
}
test('only a live high-occupancy dispatch can show the delayed provider hint', () => {
  expect(waitDeadline(undefined, 't')).toBeUndefined()
  for (const tokens of [84999, 100001]) {
    expect(
      waitDeadline(
        submitted(undefined, 't', 0, { ...session, context_usage: { tokens, window: 100000 } }),
        't',
      ),
    ).toBeUndefined()
  }
  const wait = submitted()
  const deadline = waitDeadline(wait, 't')
  expect(deadline).toBe(60000)
  expect(waitDeadline(wait, 'another')).toBeUndefined()
  const work = workingRow(
    'session',
    'connecting',
    { id: 't', status: 'running', started_at: 0 } as never,
    undefined,
    deadline,
  )!
  expect(workingLabel(work, 59, 59999)).toBe('Sending prompt…')
  expect(workingLabel(work, 60, 60000)).toBe('Waiting · provider may be compacting')
  expect(workingLabel({ ...work, phase: 'background' }, 61, 61000)).toBe(
    'Waiting for background tasks',
  )
  expect(workingLabel({ ...work, setup: 'Booting' }, 61, 61000)).toBe('Booting')
})
test('echoes, steers and whitespace preserve the deadline, real activity clears it', () => {
  const wait = submitted()
  expect(submitted(wait, 't', 9000)).toBe(wait)
  expect(
    submitted(wait, 'steer', 9000, {
      ...session,
      turns: [{ id: 't', status: 'running' } as never],
    }),
  ).toBe(wait)
  expect(apply(wait, 'textDelta', '  ', 10)).toBe(wait)
  for (const kind of [
    'textDelta',
    'reasoningDelta',
    'permission',
    'activity',
    'userInputRequested',
    'turnFinished',
    'error',
    'connected',
    'turnParked',
    'turnCancelled',
  ]) {
    expect(waitDeadline(apply(wait, kind, 'ok', 70000), 't')).toBeUndefined()
  }
  expect(apply(wait, 'activity', {}, 70000).samples).toEqual([])
  expect(
    apply(wait, 'richActivity', { title_i18n: { key: 'activity.compacted' } }, 900).samples,
  ).toEqual([])
})
test('normal waits teach the rolling median without accepting suspected compaction', () => {
  let state: CompactionWait | undefined
  for (const [id, ms] of [10, 20000, 18000, 15000, 22000].entries()) {
    state = apply(submitted(state, String(id)), 'textDelta', 'a', ms)
  }
  expect(waitDeadline(submitted(state), 't')).toBe(54000)
  for (let i = 0; i < 25; i++) state = apply(submitted(state, 'fast' + i), 'activity', {}, 100)
  expect(state?.samples).toHaveLength(20)
  expect(waitDeadline(submitted(state), 't')).toBe(30000)
})
test('context and model changes invalidate the original timing evidence', () => {
  const wait = submitted()
  expect(
    waitDeadline(apply(wait, 'usageUpdated', { contextWindow: 110000 }, 1000), 't'),
  ).toBeUndefined()
  expect(
    waitDeadline(apply(wait, 'usageUpdated', { contextTokens: 40000 }, 62000), 't'),
  ).toBeUndefined()
  const changed = { ...session, model: 'next' }
  const stale = submitted(wait, 'next', 100, changed)
  expect(waitDeadline(stale, 'next')).toBeUndefined()
  const fresh = apply(stale, 'usageUpdated', { contextTokens: 85000 }, 200, changed)
  expect(waitDeadline(submitted(fresh, 'new', 300, changed), 'new')).toBe(60300)
})

test('a large drop after a stall leaves likely evidence in the panel until the next prompt', () => {
  const wait = submitted()
  const drop = { contextTokens: 40000 }
  expect(apply(wait, 'usageUpdated', drop, 59000).prompt?.likely).toBeUndefined()
  const likely = apply(wait, 'usageUpdated', drop, 62000)
  const finished = apply(likely, 'turnFinished', {}, 63000)
  expect(finished.prompt?.likely).toBe(true)
  expect(submitted(finished, 'next', 64000).prompt?.likely).toBeUndefined()
})
