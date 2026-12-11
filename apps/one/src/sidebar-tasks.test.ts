import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import { sidebarTaskVisible } from './sidebar-tasks'

test('shows saved task projections but excludes archived, side and finalized planning tasks', () => {
  const projection = {
    detail_loaded: false,
    turns: [],
    messages: [],
    provider_cursor: null,
  } as unknown as AgentSession
  expect(sidebarTaskVisible(projection)).toBe(true)
  expect(sidebarTaskVisible({ ...projection, archived_at: 1 })).toBe(false)
  expect(sidebarTaskVisible({ ...projection, side_chat_of: 'parent' })).toBe(false)
  expect(sidebarTaskVisible({ ...projection, planning: { finalizedAt: 1 } } as AgentSession)).toBe(
    false,
  )
  expect(sidebarTaskVisible({ ...projection, detail_loaded: true })).toBe(false)
  expect(
    sidebarTaskVisible({
      ...projection,
      detail_loaded: true,
      provider_cursor: { provider: 'codex', threadId: 'thread' },
    } as AgentSession),
  ).toBe(true)
})
