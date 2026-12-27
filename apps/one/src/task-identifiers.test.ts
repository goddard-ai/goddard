import { expect, test } from 'bun:test'
import type { ProviderResumeCursor } from '@waku/client'
import { taskIdentifiers } from './task-identifiers'

test('task details and palette expose only established CLI identifiers and preserve the original value', () => {
  const ids = (provider_cursor: ProviderResumeCursor | null) =>
    taskIdentifiers({ id: 'task-id', provider_cursor }).map((item) => item.value)
  expect(ids(null)).toEqual(['task-id'])
  expect(ids({ provider: 'codex', threadId: '  ' })).toEqual(['task-id'])
  expect(ids({ provider: 'amp', threadId: 'native', forkContext: 'other' })).toEqual([
    'task-id',
    'native',
  ])
  expect(ids({ provider: 'antigravity', conversationId: 'conversation' })).toEqual([
    'task-id',
    'conversation',
  ])
  expect(ids({ provider: 'claude', sessionId: ' session ', resumeAt: 'message' })).toEqual([
    'task-id',
    ' session ',
  ])
})
