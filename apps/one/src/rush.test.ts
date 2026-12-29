import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { newTask } from './new-task'
import { partitionRush, promoteRush } from './rush'

test('Rush precedes pin and dormancy without modifying either or limiting history', () => {
  const tasks = Array.from({ length: 30 }, (_, i) => ({
    ...newTask('project'),
    id: String(i),
    created_at: i,
    last_reply_at: 50 - i,
    pinned_at: i === 1 ? 10 : null,
    dormant_at: 11,
  }))
  const ids = new Set(tasks.slice(1).map((task) => task.id))
  const { priority, regular } = partitionRush(tasks, ids, 'last_updated')
  expect(regular).toEqual([tasks[0]])
  expect(priority).toEqual(tasks.slice(1))
  expect(partitionRush(tasks, ids, 'last_created').priority).toEqual(tasks.slice(1).reverse())
  ids.delete('1')
  expect(partitionRush(tasks, ids, 'last_created').regular[1]).toMatchObject({
    id: '1',
    pinned_at: 10,
    dormant_at: 11,
  })
})

function setup(tier = 'fast', defaultTier = 'default') {
  const task: AgentSession = { ...newTask('p'), model: 'm' }
  const state = { current: true, latest: { ...task }, writes: [] as any[], cancelAt: '' }
  const client = {
    connected: true,
    async request(req: any) {
      if (state.cancelAt === req.type) state.current = false
      switch (req.type) {
        case 'getSettings':
          return { type: 'settings', settings: {} }
        case 'probeProvider':
          return {
            type: 'providerProbe',
            probe: {
              models: [
                { id: 'other', service_tiers: [{ id: 'fast' }] },
                {
                  id: 'm',
                  service_tiers: [{ id: tier, label: 'Fast' }],
                  default_service_tier: defaultTier,
                },
              ],
            },
          }
        case 'hydrateSession':
          return { type: 'session', session: state.latest }
        case 'updateTaskMetadata':
          state.writes.push(req.updates)
          return { type: 'taskStateSaved', sessions: [{ ...task, service_tier: 'fast' }] }
        default:
          throw new Error(req.type)
      }
    },
  } as unknown as WakuClient
  return { task, state, run: () => promoteRush(client, task, () => state.current) }
}

test('Rush changes only the matching task configuration and leaves a running provider alone', async () => {
  const { task, state, run } = setup()
  state.latest.status = 'working'
  expect(await run()).toBe(true)
  expect(state.writes).toEqual([
    [
      expect.objectContaining({
        session_id: task.id,
        edit: expect.objectContaining({
          type: 'configuration',
          configuration: expect.objectContaining({
            options: expect.objectContaining({ serviceTier: 'fast' }),
          }),
        }),
      }),
    ],
  ])
})

test('Rush requires an exact fast tier and honors the effective model default', async () => {
  for (const { state, run } of [setup('priority'), setup('fast', 'fast')]) {
    await run()
    expect(state.writes).toEqual([])
  }
})

test('Rush drops stale model, privacy, history, archive and window changes before saving', async () => {
  for (const patch of [
    { model: 'other' },
    { incognito: true },
    { history_generation: 2 },
    { archived_at: 1 },
    { project_id: 'other' },
  ]) {
    const { state, run } = setup()
    Object.assign(state.latest, patch)
    await run()
    expect(state.writes).toEqual([])
  }
  for (const cancelAt of ['probeProvider', 'hydrateSession']) {
    const { state, run } = setup()
    state.cancelAt = cancelAt
    await run()
    expect(state.writes).toEqual([])
  }
})
