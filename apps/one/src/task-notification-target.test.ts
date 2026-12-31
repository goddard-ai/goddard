import { expect, test } from 'bun:test'
import { remoteTaskNotificationId, taskNotificationTarget, taskNotificationVisits } from './task-notification-target'

const taskId = '3c42e609-1cc7-41d5-8172-530620df5c91'
const remoteScope = 'remote-terminal-v1:' + 'a'.repeat(64)

test('keeps local task notifications compatible and rejects another daemon', () => {
  const identifier = `task-${taskId}`
  expect(taskNotificationTarget(identifier, { taskId, daemonIdentity: 'local' }, 'local'))
    .toEqual({ taskId, identifier })
  expect(taskNotificationTarget(identifier, { taskId, daemonIdentity: 'other' }, 'local'))
    .toBeNull()
})

test('separates notification identifiers for matching task IDs on different remotes', () => {
  const identifier = remoteTaskNotificationId(remoteScope, taskId)
  const data = { taskId, remoteScope, remoteHostId: 'workstation' }
  expect(taskNotificationTarget(identifier, data, 'local')).toEqual({
    taskId, identifier, remote: { hostId: 'workstation', scope: remoteScope },
  })
  const secondScope = 'remote-terminal-v1:' + 'b'.repeat(64)
  expect(remoteTaskNotificationId(secondScope, taskId)).not.toBe(identifier)
  expect(taskNotificationTarget(identifier, { ...data, remoteScope: secondScope }, 'local')).toBeNull()
  expect(taskNotificationTarget(identifier, { ...data, remoteHostId: '' }, 'local')).toBeNull()
})

test('batched taps retire earlier responses before a remote reconnect completes', () => {
  const acknowledged: string[] = []
  const visits = taskNotificationVisits((id) => acknowledged.push(id))
  const remote = visits.receive({
    identifier: 'remote', taskId, remote: { hostId: 'workstation', scope: remoteScope },
  }, 2)
  const local = visits.receive({ identifier: 'local', taskId }, 2)
  expect(acknowledged).toEqual(['remote'])
  expect(visits.owns(remote)).toBe(false)
  visits.finish(remote)
  expect(visits.owns(local)).toBe(true)
  visits.finish(local)
  visits.finish(local)
  expect(acknowledged).toEqual(['remote', 'local'])
})

test('a second tap with the same identifier remains pending until its own visit finishes', () => {
  const acknowledged: string[] = []
  const visits = taskNotificationVisits((id) => acknowledged.push(id))
  const target = { identifier: 'local', taskId }
  const first = visits.receive(target, 3)
  const next = visits.receive(target, 3)
  visits.finish(first)
  expect(acknowledged).toEqual([])
  expect(visits.owns(next)).toBe(true)
  visits.finish(next)
  expect(acknowledged).toEqual(['local'])
})
