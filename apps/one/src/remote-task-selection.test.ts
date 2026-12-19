import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { proxy } from 'onyxia/valtio'
import { createRemoteTaskSelection } from './remote-task-selection'

test('live interest follows the selected transport even when task IDs match', async () => {
  const hosts = proxy({ online: true })
  const watching = new Set<string>()
  function clientFor(host: string) {
    return {
      connected: true,
      taskViewsAvailable: true,
      transcriptWindowsAvailable: true,
      runtimeEventsEnabled: true,
      subscribe() {
        watching.add(host)
        return () => watching.delete(host)
      },
      async request(command: { type: string }) {
        if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: host }
        if (command.type === 'readTranscriptWindow')
          return { type: 'transcriptWindow', window: { sessionId: 'same', entries: [] } }
        return { type: 'ack' }
      },
    } as unknown as WakuClient
  }
  const clients = new Map(['a', 'b'].map((id) => [id, clientFor(id)]))
  const selection = createRemoteTaskSelection(
    hosts,
    async ({ hostId }) => ({ client: clients.get(hostId)! }),
    ({ hostId }) => ({
      client: hosts.online ? clients.get(hostId)! : null,
      task: { id: 'same', status: 'working' },
    }),
  )
  for (const hostId of ['a', 'b']) {
    await selection.select({ hostId, identity: {}, projectId: 'project', sessionId: 'same' })
    expect([...watching]).toEqual([hostId])
  }
  hosts.online = false
  expect(watching.size).toBe(0)
  expect(selection.live.taskId).toBeNull()
  hosts.online = true
  await Promise.resolve()
  expect([...watching]).toEqual(['b'])
  selection.dispose()
  expect(watching.size).toBe(0)
})
