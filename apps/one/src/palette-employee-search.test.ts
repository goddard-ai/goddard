import { expect, test } from 'bun:test'
import type { AgentHistorySearchHit, WakuClient } from '@waku/client'
import { employeeResult, scheduleEmployeeSearch } from './palette-employee-search'

const archived = {
  title: 'Audit',
  person: 'Lou',
  jobTitle: 'Review',
  project: 'One',
  taskId: 'archived',
  messageId: 'evidence',
  excerpt: 'Matched passage',
  archived: true,
  employeeExpired: true,
  updatedAt: 3,
} as AgentHistorySearchHit

function fixture(request: (command: unknown) => Promise<unknown>) {
  return { connected: true, request } as unknown as WakuClient
}

test('Employee listing asks the local daemon for the configured window and preserves hit order', async () => {
  const hits = [archived, { ...archived, taskId: 'newer', updatedAt: 9 }]
  const calls: unknown[] = []
  const client = fixture(async (command) => {
    calls.push(command)
    return { type: 'boss', result: { type: 'historySearch', result: { hits } } }
  })
  const before = Math.floor(Date.now() / 1000)
  const result = await new Promise<AgentHistorySearchHit[]>((resolve) => {
    scheduleEmployeeSearch(client, '   ', 7, 'en', resolve)
  })
  expect(result).toEqual(hits)
  expect(calls).toEqual([
    {
      type: 'boss',
      operation: {
        type: 'historySearch',
        query: '',
        project: null,
        person: null,
        after: expect.any(String),
        before: null,
        kind: 'employee',
        limit: 20,
        offset: 0,
      },
    },
  ])
  const after = Number((calls[0] as { operation: { after: string } }).operation.after)
  expect(after).toBeGreaterThanOrEqual(before - 7 * 86400)
  expect(after).toBeLessThanOrEqual(Math.floor(Date.now() / 1000) - 7 * 86400)
})

test('Employee rows retain the matched message and archived metadata without duplicate names', () => {
  const row = employeeResult(archived, 'en')
  expect(row.detail).toContain('Lou · One · Task archived.')
  expect(row.employee).toMatchObject({
    taskId: 'archived',
    messageId: 'evidence',
    excerpt: 'Matched passage',
  })
  expect(
    employeeResult(
      { ...archived, person: archived.title, archived: false, employeeExpired: false },
      'en',
    ).detail,
  ).toBe('One')
})

test('Leaving the view suppresses both a queued request and an in-flight result', async () => {
  const calls: unknown[] = []
  const started = Promise.withResolvers<void>()
  const reply = Promise.withResolvers<unknown>()
  const client = fixture(async (command) => {
    calls.push(command)
    started.resolve()
    return reply.promise
  })
  const updates: unknown[] = []
  const publish = (hits: AgentHistorySearchHit[]) => updates.push(hits)
  scheduleEmployeeSearch(client, 'early', 3, 'en', publish)()
  const cancel = scheduleEmployeeSearch(client, '  Lou  ', 3, 'en', publish)
  await started.promise
  cancel()
  reply.resolve({ type: 'boss', result: { type: 'historySearch', result: { hits: [archived] } } })
  await Bun.sleep(0)
  expect(calls).toEqual([
    expect.objectContaining({ operation: expect.objectContaining({ query: 'Lou' }) }),
  ])
  expect(updates).toEqual([])
})

test('Unexpected daemon responses clear previous hits and surface an error', async () => {
  const client = fixture(async () => ({ type: 'boss', result: { type: 'state' } }))
  const page = await new Promise<unknown>((resolve) =>
    scheduleEmployeeSearch(client, 'Lou', 3, 'en', (hits, error) => resolve({ hits, error })),
  )
  expect(page).toEqual({ hits: [], error: expect.any(String) })
})
