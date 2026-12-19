import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import type { WorkspaceCatalogs } from './remote-host-settings'
import { createAttentionNavigation } from './attention-navigation'
import { remoteAttention } from './remote-attention'
import { remoteDateGroups } from './remote-date-groups'
import { createUnseenReplies } from './unseen-replies'

test('attention shortcuts isolate matching task and project IDs and mark only original hosts read', () => {
  const hosts = ['first', 'starred', 'offline']
  const identities = new Map(hosts.map((host) => [host, {}]))
  const stores = new Map<object, ReturnType<typeof createUnseenReplies>>()
  const task = {
    id: 'same',
    project_id: 'project',
    status: 'idle',
    last_reply_at: 10,
    created_at: 1,
  } as AgentSession
  const rows = hosts.map((hostId) => {
    const identity = identities.get(hostId)!
    const store = createUnseenReplies()
    store.setDaemon(hostId)
    store.markUnread(task)
    stores.set(identity, store)
    return {
      task,
      hostName: hostId,
      status: hostId === 'offline' ? 'Offline' : null,
      target: { hostId, identity, sessionId: task.id, projectId: task.project_id },
    }
  })
  const catalogs = {
    hosts: Object.fromEntries(
      hosts.map((host) => [
        host,
        {
          catalog: {
            type: 'taskState',
            projects: [{ id: 'project', starred: host === 'starred' }],
          },
        },
      ]),
    ),
    identityFor: (host: string) => identities.get(host),
    repliesFor: (identity: object) => stores.get(identity),
  } as unknown as WorkspaceCatalogs
  const { targets } = remoteDateGroups(rows, Date.now(), 4, null, false)
  const remote = remoteAttention(catalogs, targets)
  const nav = createAttentionNavigation()
  expect(remote.unread).toBe(true)
  expect(remote.tasks.size).toBe(2)
  const next = nav.next(
    [task, ...remote.tasks.values()],
    remote.projects,
    remote.watermarks,
    task.id,
    {
      starredIdleBeforeUnseen: false,
      preferStarredWhenNothingUnread: false,
      dormantAfterDays: null,
    },
  )
  expect(targets.get(next!)?.target.hostId).toBe('starred')
  identities.set('first', {})
  remote.markAllRead()
  expect(rows.map((row) => stores.get(row.target.identity)!.watermarks.same)).toEqual([-1, 10, 10])
  expect(remoteAttention(catalogs, targets).unread).toBe(false)
})
