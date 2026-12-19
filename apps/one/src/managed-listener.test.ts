import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createManagedListener, listenerFields } from './managed-listener-core'

const defaults = {
  token: 'fixture-only',
  allowedOrigins: ['http://localhost:3001'],
  listenerPort: 4178,
}
function fixture() {
  const calls: Array<{ exposure: { port: number; allowedOrigins: string[] } | null }> = []
  let raw: string | null = null
  const storage = {
    read: () => raw,
    write: (text: string) => {
      raw = text
    },
  }
  const client = {
    connected: true,
    request: async (command: (typeof calls)[number]) => {
      calls.push(command)
      return { type: 'exposure', port: command.exposure?.port ?? null }
    },
  } as unknown as WakuClient
  return { calls, storage, client, listener: createManagedListener(storage) }
}

test('listener fields match the Rust exact origin parser and reject invalid ports', () => {
  expect(
    listenerFields(' 443 ', 'HTTPS://Example.ORG:443/, ,https://example.org,http://localhost:3001')
      .allowedOrigins,
  ).toEqual(['https://example.org', 'http://localhost:3001'])
  for (const bad of ['0', '65536', '1e3', '3.5', ''])
    expect(() => listenerFields(bad, '')).toThrow()
  for (const bad of [
    'ws://example.org',
    'http://example.org/a',
    'http://example.org?',
    'http://example.org#',
    'http://user@example.org',
    '*',
  ])
    expect(() => listenerFields('1234', bad)).toThrow()
})
test('default startup stays local, enabling persists no token, disable ignores incomplete input', async () => {
  const { calls, client, storage, listener } = fixture()
  await listener.restore(client, defaults)
  expect(calls).toHaveLength(0)
  expect(listener.state.settings?.port).toBe(4178)
  await listener.apply(client, true, '5000', 'https://example.org')
  expect(calls[0]?.exposure?.port).toBe(5000)
  expect(storage.read()).not.toContain(defaults.token)
  await listener.apply(client, false, 'bad', 'bad')
  expect(calls[1]?.exposure).toBeNull()
  const restarted = createManagedListener(storage)
  await restarted.restore(client, { ...defaults, exposure: { ...defaults, port: 1234 } })
  expect(calls).toHaveLength(2)
  expect(restarted.state.settings?.enabled).toBe(false)
  expect(restarted.state.settings?.port).toBe(5000)
})
test('a dropped disable acknowledgement cannot reopen a listener on reconnect', async () => {
  const { client, calls, storage, listener } = fixture()
  await listener.restore(client, defaults)
  await listener.apply(client, true, '4321', '')
  const request = client.request
  client.request = async () => {
    throw new Error('private transport output')
  }
  await listener.apply(client, false, '', '')
  expect(listener.state.error).not.toContain('private')
  client.request = request
  await listener.restore(client, defaults)
  expect(calls.at(-1)?.exposure).toBeNull()
  expect(JSON.parse(storage.read()!).enabled).toBe(false)
})
test('an acknowledged change wins over overlapping reconnects and stale clients cannot write', async () => {
  const { client, listener, calls } = fixture()
  await listener.restore(client, defaults)
  let release!: () => void
  const replacement = { ...client } as WakuClient
  client.request = () =>
    new Promise((resolve) => {
      release = () => resolve({ type: 'exposure', port: 7777 })
    })
  const changed = listener.apply(client, true, '7777', '')
  await Promise.resolve()
  const stale = listener.restore(client, defaults)
  const current = listener.restore(replacement, defaults)
  release()
  await changed
  expect(await stale).toBe(false)
  expect(await current).toBe(true)
  await listener.apply(client, false, '', '')
  expect(calls.map((c) => c.exposure?.port)).toEqual([7777])
  expect(listener.state.pending).toBe(false)
})
test('bad preferences fail closed and refused changes never overwrite saved settings', async () => {
  const { client, storage, calls, listener } = fixture()
  storage.write('broken')
  await listener.restore(client, { ...defaults, exposure: { ...defaults, port: 1234 } })
  expect(calls).toHaveLength(0)
  expect(listener.state.error).toContain('Invalid')
  client.request = async (command) =>
    command.type === 'setDaemonExposure' && !command.exposure
      ? { type: 'exposure', port: null }
      : { type: 'ack' }
  await listener.apply(client, true, '1234', '')
  expect(storage.read()).toBe('broken')
  expect(listener.state.settings?.enabled).toBe(false)
})
test('a storage failure reports the active change without leaking credentials', async () => {
  const { client, storage, listener } = fixture()
  storage.write = () => {
    throw new Error(defaults.token)
  }
  await listener.restore(client, defaults)
  await listener.apply(client, true, '4321', '')
  expect(listener.state.settings?.enabled).toBe(true)
  expect(listener.state.error).toContain('Could not save')
  expect(JSON.stringify(listener.state)).not.toContain(defaults.token)
})

test('an ambiguous enable is followed by a confirmed close before reporting local only', async () => {
  const { listener, client, storage, calls } = fixture()
  await listener.restore(client, defaults)
  const request = client.request
  client.request = async (command) => {
    const response = await request(command)
    if (command.type === 'setDaemonExposure' && command.exposure) throw new Error('reply lost')
    return response
  }
  await listener.apply(client, true, '4321', '')
  expect(calls.map((c) => c.exposure?.port ?? null)).toEqual([4321, null])
  expect(storage.read()).toBeNull()
  expect(listener.state.settings?.enabled).toBe(false)
})

test('an unavailable saved port leaves the local workspace usable once closure is confirmed', async () => {
  const { listener, client, calls } = fixture()
  const request = client.request
  client.request = async (command) => {
    if (command.type === 'setDaemonExposure' && command.exposure) throw new Error('bind failed')
    return request(command)
  }
  expect(
    await listener.restore(client, { ...defaults, exposure: { ...defaults, port: 4321 } }),
  ).toBe(true)
  expect(calls[0]?.exposure).toBeNull()
  expect(listener.state.settings?.enabled).toBe(false)
  expect(listener.state.error).toContain('off')
})

async function rotationFixture() {
  const { storage, client, calls } = fixture()
  const items = new Map<string, string>()
  const credentials = {
    get: async (id: string) => items.get(id) ?? null,
    set: async (id: string, value: string) => {
      items.set(id, value)
    },
    remove: async (id: string) => {
      items.delete(id)
    },
  }
  const preferences = { ...storage, credentials }
  const listener = createManagedListener(preferences)
  await listener.restore(client, defaults)
  await listener.apply(client, true, '4321', '')
  return { preferences, client, calls, items, listener }
}

test('rotation commits a Keychain reference only after acknowledgement and survives a cold start', async () => {
  const { preferences, client, items, listener } = await rotationFixture()
  const rotating = listener.regenerate(client, '4433', 'https://example.org')
  expect(listener.credential(client)).toBeNull()
  await rotating
  const replacement = listener.credential(client)!
  expect(!!replacement && replacement !== defaults.token).toBe(true)
  expect(preferences.read()!.includes(replacement)).toBe(false)
  expect(JSON.stringify(listener.state).includes(replacement)).toBe(false)
  expect(items.size).toBe(1)
  const restarted = createManagedListener(preferences)
  await restarted.restore(client, defaults)
  expect(restarted.credential(client) === replacement).toBe(true)
  expect(restarted.state.settings?.port).toBe(4433)
  await restarted.regenerate(client, '4433', '')
  expect(items.size).toBe(1)
  expect(restarted.credential(client) !== replacement).toBe(true)
  await restarted.apply(client, false, '', '')
  expect(restarted.credential(client)).toBeNull()
})

test('missing Keychain material keeps the listener off without reverting to an old token', async () => {
  const { preferences, client, calls, items, listener } = await rotationFixture()
  await listener.regenerate(client, '4321', '')
  items.clear()
  calls.length = 0
  const restarted = createManagedListener(preferences)
  await restarted.restore(client, defaults)
  await restarted.apply(client, true, '4321', '')
  expect(restarted.credential(client)).toBeNull()
  expect(restarted.state.settings?.enabled).toBe(false)
  expect(calls.every((command) => command.exposure === null)).toBe(true)
})

test('a rejected Keychain write never sends or persists the replacement', async () => {
  const { preferences, client, calls, items, listener } = await rotationFixture()
  const before = preferences.read()
  preferences.credentials.set = async () => {
    throw new Error('private storage failure')
  }
  await listener.regenerate(client, '4433', '')
  expect(calls.length).toBe(1)
  expect(items.size).toBe(0)
  expect(preferences.read()).toBe(before)
  expect(listener.state.error).not.toContain('private')
  expect(listener.credential(client) === defaults.token).toBe(true)
})

test('a failed preference write restores the previous credential and cleans up the staged item', async () => {
  const { preferences, client, calls, items, listener } = await rotationFixture()
  preferences.write = () => {
    throw new Error('unavailable')
  }
  await listener.regenerate(client, '4433', '')
  expect(calls.map((command) => command.exposure?.port)).toEqual([4321, 4433, 4321])
  expect(items.size).toBe(0)
  expect(listener.credential(client) === defaults.token).toBe(true)
  expect(listener.state.uncertain).toBe(false)
})

test('a reconnect during Keychain staging retires the attempt before changing the daemon', async () => {
  const { preferences, client, calls, items, listener } = await rotationFixture()
  let release!: () => void
  const write = preferences.credentials.set
  preferences.credentials.set = async (id, value) => {
    await new Promise<void>((resolve) => {
      release = resolve
    })
    await write(id, value)
  }
  const operation = listener.regenerate(client, '4433', '')
  await Promise.resolve()
  const replacement = { ...client } as WakuClient
  const reconnect = listener.restore(replacement, defaults)
  release()
  await Promise.all([operation, reconnect])
  expect(calls.map((command) => command.exposure?.port)).toEqual([4321, 4321])
  expect(items.size).toBe(0)
  expect(listener.credential(client)).toBeNull()
  expect(listener.credential(replacement) === defaults.token).toBe(true)
})
