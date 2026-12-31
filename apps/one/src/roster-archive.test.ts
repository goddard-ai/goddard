import { expect, test } from 'bun:test'
import type { BossEmployee, WakuClient } from '@waku/client'
import {
  cancelQueuedEmployee,
  dismissalKey,
  dismissEmployee,
  readDismissals,
} from './roster-archive'
import { sidebarRoster } from './employee-sidebar'

const member = { sessionId: 'chat', state: 'queued', identity: { id: 'employee' } } as BossEmployee

test('cancellation targets only a still queued employee on the same host, even without a session shell', async () => {
  const commands: unknown[] = []
  let current = true
  let latest = member
  let result = 'saved'
  const client = {
    connected: true,
    async request(command: { operation: { type: string } }) {
      commands.push(command.operation)
      return {
        type: 'boss',
        result:
          command.operation.type === 'view'
            ? { type: 'state', state: { employees: [latest] } }
            : { type: result },
      }
    },
  } as unknown as WakuClient
  const cancel = () => cancelQueuedEmployee(client, member, () => current)
  await cancel()
  expect(commands).toEqual([
    { type: 'view' },
    { type: 'control', sessionId: 'chat', action: { type: 'stop' } },
  ])
  result = 'state'
  await expect(cancel()).rejects.toThrow('confirm')
  commands.length = 0
  latest = { ...member, state: 'working' }
  await expect(cancel()).rejects.toThrow('queued')
  latest = { ...member, identity: { ...member.identity, id: 'other' } }
  await expect(cancel()).rejects.toThrow('queued')
  latest = member
  const pending = cancel()
  current = false
  await expect(pending).rejects.toThrow()
  expect(commands).toEqual([{ type: 'view' }, { type: 'view' }, { type: 'view' }])
})

test('sidebar dismissals survive restart, stay host scoped, and never hide revived employees', () => {
  const values = new Map<string, string>()
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => void values.set(key, value),
  }
  const key = dismissalKey('desktop')
  dismissEmployee(storage, key, JSON.stringify(['remote', 'chat']))
  const ids = new Set(readDismissals(storage, key))
  const roster = { employees: [{ ...member, expired: true }], planning: [] }
  expect(sidebarRoster(roster, [], ids, 'remote').rows).toHaveLength(0)
  expect(sidebarRoster(roster, [], ids).rows).toHaveLength(1)
  expect(readDismissals(storage, dismissalKey('other'))).toEqual([])
  roster.employees[0].expired = false
  expect(sidebarRoster(roster, [], ids, 'remote').rows).toHaveLength(1)
})
