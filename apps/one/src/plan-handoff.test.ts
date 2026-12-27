import { expect, test } from 'bun:test'
import type { Command, WakuClient } from '@waku/client'
import { openPlanBoss } from './plan-handoff'

const source = { provider: 'codex', model: 'selected-model', runtime_mode: 'ask' } as const
function fixture(options: { enabled?: boolean; leaveAfter?: number; session?: object } = {}) {
  const calls: Command[] = []
  const client = {
    connected: true,
    async request(command: Command) {
      calls.push(command)
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { boss_experiment_enabled: options.enabled ?? true } }
      return {
        type: 'boss',
        result: {
          type: 'session',
          project: { id: 'boss' },
          session: {
            id: 'chat',
            project_id: 'boss',
            boss_managed: true,
            detail_loaded: false,
            ...options.session,
          },
        },
      }
    },
  } as unknown as WakuClient
  return {
    calls,
    open: () => openPlanBoss(client, source, () => calls.length !== options.leaveAfter),
  }
}

test('handoff opens the owning daemon’s chat using planning runtime options', async () => {
  const f = fixture()
  expect((await f.open())?.id).toBe('chat')
  expect(f.calls).toEqual([
    { type: 'getSettings' },
    {
      type: 'boss',
      operation: {
        type: 'open',
        provider: 'codex',
        model: 'selected-model',
        mode: 'ask',
      },
    },
  ])
})

test('disabled Boss experiment does not create a chat', async () => {
  const f = fixture({ enabled: false })
  expect(await f.open()).toBeUndefined()
  expect(f.calls).toHaveLength(1)
})

test('leaving before or during the handoff prevents late navigation', async () => {
  for (const leaveAfter of [0, 1, 2]) {
    const f = fixture({ leaveAfter })
    expect(await f.open()).toBeUndefined()
    expect(f.calls).toHaveLength(leaveAfter)
  }
})

test('refuse archived, planning, unmanaged or wrong-project destinations', async () => {
  for (const session of [
    { archived_at: 1 },
    { planning: {} },
    { boss_managed: false },
    { project_id: 'other' },
  ]) {
    const f = fixture({ session })
    await expect(f.open()).rejects.toThrow('no longer available')
    expect(f.calls).toHaveLength(2)
  }
})
