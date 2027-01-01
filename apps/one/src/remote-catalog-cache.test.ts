import { remoteMessageOwner } from './remote-draft-owner'
import { expect, test } from 'bun:test'
import type { ResponsePayload, WakuClient } from '@waku/client'
import { remoteCatalogCache } from './remote-catalog-cache'
import { createRemoteDaemons } from './remote-daemons'
import { createDesktopWorkspaceCatalogs } from './desktop-workspace-catalogs'
import type { RemoteHost } from './remote-host-records'

const host: RemoteHost = {
  id: '00000000-0000-0000-0000-000000000001',
  name: 'Remote',
  transport: { kind: 'ssh', destination: 'fixture' },
}
const project = {
  id: '00000000-0000-0000-0000-000000000002',
  name: 'Project',
  path: '/repo',
  bookmark: [123],
  temporary: false,
}
const session = {
  id: '00000000-0000-0000-0000-000000000003',
  project_id: project.id,
  created_at: 1,
  last_reply_at: 5,
  title: 'private text',
}
const catalog = { projects: [project], sessions: [session] }
function fixture() {
  const data = new Map<string, string>()
  const storage = {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => {
      data.set(key, value)
    },
  }
  const cache = remoteCatalogCache(
    host,
    'desktop',
    storage,
    () => ({ [host.id]: catalog }),
    'fixture',
  )
  return { cache, data, storage }
}

test('legacy snapshots seed only the selected host and One saves only discovery fields', () => {
  const { cache, data, storage } = fixture()
  const seed = cache.load()!
  expect(seed.projects[0]?.path).toBe('/repo')
  expect(seed.sessions[0]?.last_reply_at).toBe(5)
  expect(seed.sessions[0]).not.toHaveProperty('title')
  cache.save({ ...catalog, projectlessRoot: '/tasks' })
  const raw = Array.from(data.values())[0]!
  expect(raw).not.toContain('bookmark')
  expect(raw).not.toContain('private text')
  expect(cache.load()?.projectlessRoot).toBe('/tasks')
  const moved: RemoteHost = { ...host, transport: { kind: 'ssh', destination: 'other' } }
  expect(
    remoteCatalogCache(moved, 'desktop', storage, () => ({ [host.id]: catalog }), 'fixture').load(),
  ).toBeNull()
  expect(remoteCatalogCache(host, 'another', storage, () => null, 'fixture').load()).toBeNull()
})

test('cached projects are discoverable but cannot route while a replacement catalog loads', async () => {
  const { cache } = fixture()
  type Catalog = Extract<ResponsePayload, { type: 'taskState' }>
  let release!: (catalog: Catalog) => void
  const pending = new Promise<Catalog>((resolve) => {
    release = resolve
  })
  let started!: () => void
  const loading = new Promise<void>((resolve) => {
    started = resolve
  })
  const client = {} as WakuClient
  const remotes = createRemoteDaemons(async () => ({
    client,
    close() {},
    subscribe: () => () => {},
    load: () => {
      started()
      return pending
    },
  }))
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  remotes.setHosts([{ ...host, cache }])
  expect(catalogs.hosts[host.id]?.catalog?.projects[0]?.name).toBe('Project')
  expect(catalogs.remoteSidebarTasks()).toEqual([])
  const background = remotes.connect(host.id)
  await loading
  const opening = catalogs.connectRemoteProject(host.id, project.id, project.path)
  const moved = catalogs.connectRemoteProject(host.id, project.id, '/moved')
  expect(remotes.clientFor(host.id)).toBeNull()
  expect(() =>
    catalogs.routing.clientForSession({ kind: 'remote', hostId: host.id }, session.id),
  ).toThrow('disconnected')
  release({
    type: 'taskState',
    projects: [{ ...project, path: '/moved' }],
    sessions: [],
  } as unknown as Catalog)
  await background
  expect((await moved).client).toBe(client)
  await expect(opening).rejects.toThrow('Could not connect')
  expect(cache.load()?.projects[0]?.path).toBe('/moved')
  expect(cache.load()?.sessions).toEqual([])
  expect((await catalogs.connectRemoteProject(host.id, project.id, '/moved')).client).toBe(client)
  catalogs.dispose()
  await remotes.stop()
})

test('cache failures leave a successful live connection usable', async () => {
  const client = {} as WakuClient
  const remotes = createRemoteDaemons(async () => ({
    client,
    close() {},
    subscribe: () => () => {},
    load: async () =>
      ({ type: 'taskState', ...catalog }) as unknown as Extract<
        ResponsePayload,
        { type: 'taskState' }
      >,
  }))
  const fail = () => {
    throw new Error('unavailable')
  }
  remotes.setHosts([{ ...host, cache: { load: fail, save: fail } }])
  await remotes.connect(host.id)
  expect(remotes.clientFor(host.id)).toBe(client)
  expect(remotes.state.hosts[host.id]?.phase).toBe('connected')
  await remotes.stop()
})

test('offline direct catalogs require a matching connection and never store the token', async () => {
  const { storage, data } = fixture()
  const direct = {
    ...host,
    transport: { kind: 'direct', address: 'fixture:123', token: 'fixture-token' },
  } as const
  async function open(record: RemoteHost) {
    return remoteCatalogCache(
      record,
      'desktop',
      storage,
      () => ({ [host.id]: catalog }),
      await remoteMessageOwner('desktop', record),
    )
  }
  const cache = await open(direct)
  cache.save(catalog)
  const [key, value] = [...data.entries()][0]!
  expect(value).not.toContain(direct.transport.token)
  expect((await open({ ...direct, name: 'renamed' })).load()?.projects[0]?.id).toBe(project.id)
  expect(
    (await open({ ...direct, transport: { ...direct.transport, token: 'new' } })).load(),
  ).toBeNull()
  data.set(key, JSON.stringify({ destination: null, catalog }))
  expect(cache.load()).toBeNull()
  data.set(key, JSON.stringify({ destination: 'fixture', catalog }))
  expect((await open(host)).load()?.projects[0]?.id).toBe(project.id)
})
