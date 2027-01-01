import { expect, test } from 'bun:test'
import type { WakuClient, ResponsePayload } from '@waku/client'
import { createRemoteWorkspaceMount, type RemoteWorkspace } from './remote-workspace-mount'
import type { RemoteHost } from './remote-host-records'

const host: RemoteHost = {
  id: 'remote',
  name: 'Build',
  transport: { kind: 'ssh', destination: 'fixture' },
}
const tick = () => new Promise((resolve) => setTimeout(resolve, 0))

test('a fresh shell exposes host management with no saved hosts and can authenticate the first one', async () => {
  const mount = createRemoteWorkspaceMount()
  const calls: string[] = []
  const client = {} as WakuClient
  const published: Array<RemoteWorkspace | null> = []
  const stop = mount(
    () => [],
    async (record, interactive) => {
      calls.push(record.id + ':' + interactive)
      return {
        client,
        close() {
          calls.push('close')
        },
        subscribe: () => () => {},
        load: async () =>
          ({
            type: 'taskState',
            projects: [{ id: 'project', path: '/work' }],
            sessions: [],
          }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>,
      }
    },
    () => null,
    (w) => published.push(w),
    () => calls.push('failed'),
  )
  await tick()
  const workspace = published[0]!
  expect(Object.keys(workspace.catalogs.hosts)).toEqual([])
  await workspace.catalogs.applyHostEdit([host], host.id)
  const project = await workspace.catalogs.connectRemoteProject(host.id, 'project', '/work')
  expect(project.client).toBe(client)
  stop()
  stop()
  expect(published).toHaveLength(2)
  expect(published[1]).toBeNull()
  await tick()
  expect(calls).toEqual(['remote:true', 'close'])
})

test('settings failure does not strand a later shell and startup never prompts', async () => {
  const mount = createRemoteWorkspaceMount()
  const calls: string[] = []
  const open = async (_host: RemoteHost, interactive: boolean): Promise<never> => {
    calls.push('open:' + interactive)
    throw new Error('offline')
  }
  const failed = () => calls.push('failed')
  const first = mount(
    () => {
      throw new Error('settings unavailable')
    },
    open,
    () => null,
    () => {},
    failed,
  )
  await tick()
  first()
  const second = mount(
    () => [host],
    open,
    () => null,
    (workspace) => {
      if (workspace) calls.push('ready')
    },
    failed,
  )
  await tick()
  second()
  await tick()
  expect(calls).toEqual(['failed', 'ready', 'open:false'])
})

test('closing while host identities load prevents stale publication and background connections', async () => {
  const reading = Promise.withResolvers<void>()
  const loaded = Promise.withResolvers<RemoteHost[]>()
  const published: Array<RemoteWorkspace | null> = []
  const attempts: string[] = []
  const stop = createRemoteWorkspaceMount()(
    () => {
      reading.resolve()
      return loaded.promise
    },
    async record => {
      attempts.push(record.id)
      throw new Error('unexpected connection')
    },
    () => null,
    value => published.push(value),
    () => attempts.push('failed'),
  )
  await reading.promise
  stop()
  loaded.resolve([host])
  await tick()
  expect(published).toEqual([null])
  expect(attempts).toEqual([])
})
