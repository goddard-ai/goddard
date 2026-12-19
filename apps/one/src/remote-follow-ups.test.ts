import { expect, test } from 'bun:test'
import type { AgentSession, QueuedMessage, ResponsePayload, WakuClient } from '@waku/client'
import { createRemoteDaemons } from './remote-daemons'
import { createDesktopWorkspaceCatalogs } from './desktop-workspace-catalogs'
import { remoteComposerActions } from './remote-composer'

test('remote follow-ups drain on their original host after leaving the task', async () => {
  let working = true
  let queued: QueuedMessage | undefined
  const sent: string[] = []
  const task = () =>
    ({
      id: 'same',
      project_id: 'project',
      provider: 'codex',
      runtime_mode: 'full-access',
      status: working ? 'working' : 'idle',
      updated_at: working ? 1 : 2,
      messages: [],
      turns: [{ id: 'turn', status: working ? 'running' : 'completed', checkpoint: {} }],
      queued_messages: queued ? [queued] : [],
    }) as unknown as AgentSession
  const remotes = createRemoteDaemons(async ({ id }) => {
    const catalog = () =>
      ({
        type: 'taskState',
        projects: [{ id: 'project', path: '/repo' }],
        sessions: [task()],
      }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>
    return {
      client: {
        connected: true,
        async request(command: { type: string; message?: QueuedMessage }) {
          if (command.type === 'hydrateSession') return { type: 'session', session: task() }
          if (command.type === 'loadTaskState') return catalog()
          if (command.type === 'setDesktopQueuedPrompt') queued = command.message
          if (command.type === 'attachSession')
            return { type: 'sessionRuntime', runtimeId: 'runtime' }
          if (command.type === 'promptWithConfiguration') {
            sent.push(id)
            queued = undefined
          }
          return { type: 'ack' }
        },
      } as unknown as WakuClient,
      load: async () => catalog(),
      close() {},
      subscribe: () => () => {},
    }
  })
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  remotes.setHosts(
    ['a', 'b'].map((id) => ({
      id,
      name: id,
      transport: { kind: 'ssh' as const, destination: id },
    })),
  )
  await remotes.connect('a')
  await remotes.connect('b')
  const queue = catalogs.followUps.watch('a', remotes.identityFor('a')!, 'same')!
  const composer = remoteComposerActions(
    remotes.clientFor('a'),
    () => true,
    async () => {},
    () => {},
    async () => [],
    queue,
  )
  await composer.send(task(), 'next', [], false)
  expect(queued?.content).toBe('next')
  expect(sent).toEqual([])
  catalogs.selection.clear()
  working = false
  await remotes.connect('a')
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(sent).toEqual(['a'])
  expect(catalogs.selection.state.sessionId).toBeNull()
  catalogs.dispose()
  await remotes.stop()
})
