import type { ResponsePayload, WakuClient } from '@waku/client'
import { expect, test } from 'bun:test'
import { createBatchSshPlatform, type SshSystem } from './ssh-batch-platform'
import { createRemoteDaemons, RemoteTransportCleanupError } from './remote-daemons'
import { createSshRemoteFactory } from './ssh-transport'

function fixture() {
  const calls: Array<{ executable: string; args: string[]; input: unknown }> = []
  let control = false
  let port = 4000
  let forwards = 0
  const system: SshSystem = {
    createControlDirectory: async () => '/tmp/gd-one-ssh-test',
    removeControlDirectory: async () => {
      calls.push({ executable: 'remove', args: [], input: null })
    },
    controlExists: () => control,
    allocatePort: async () => ++port,
    daemonPath: () => '/app/goddard-daemon',
    run: async (executable, args, input) => {
      calls.push({ executable, args, input })
      if (args.includes('ControlMaster=yes')) control = true
      if (args.includes('exit')) control = false
      if (args.includes('forward') && ++forwards === 1) return { status: 1, stdout: '' }
      if (executable === '/usr/bin/uname' || args.includes('uname -sm'))
        return { status: 0, stdout: 'Darwin arm64\n' }
      return { status: 0, stdout: 'ok' }
    },
  }
  return {
    system,
    calls,
    loseMaster: () => {
      control = false
    },
  }
}

test('batch SSH owns its master, retries port collisions and closes the forward before the master', async () => {
  const { system, calls } = fixture()
  const master = await createBatchSshPlatform(system).start(
    'user@host',
    false,
    new AbortController().signal,
  )
  await master.run('bootstrap', new AbortController().signal)
  const forward = await master.forward(6000, new AbortController().signal)
  expect(forward.port).toBe(4002)
  await forward.close()
  await master.close()
  expect(calls[0]!.args).toContain('BatchMode=yes')
  expect(calls[0]!.args).toContain('ControlMaster=yes')
  expect(calls.find((call) => call.args.includes('sh -s'))?.input).toEqual({ text: 'bootstrap' })
  expect(calls.filter((call) => call.args.includes('forward'))).toHaveLength(2)
  expect(calls.findIndex((call) => call.args.includes('cancel'))).toBeLessThan(
    calls.findIndex((call) => call.args.includes('exit')),
  )
  expect(calls.at(-1)?.executable).toBe('remove')
})

test('fallback uploads the bundled daemon only to a matching platform', async () => {
  const { system, calls } = fixture()
  const master = await createBatchSshPlatform(system).start(
    'host',
    false,
    new AbortController().signal,
  )
  await master.uploadDaemon('0.18.0', new AbortController().signal)
  expect(calls.find((call) => (call.input as { file?: string } | null)?.file)?.input).toEqual({
    file: '/app/goddard-daemon',
  })
  await master.close()
  const other = fixture()
  const run = other.system.run
  other.system.run = async (executable, args, input, signal) =>
    args.includes('uname -sm')
      ? { status: 0, stdout: 'Linux x86_64\n' }
      : run(executable, args, input, signal)
  const wrong = await createBatchSshPlatform(other.system).start(
    'host',
    false,
    new AbortController().signal,
  )
  await expect(wrong.uploadDaemon('0.18.0', new AbortController().signal)).rejects.toThrow(
    'platform does not match',
  )
  expect(other.calls.some((call) => (call.input as { file?: string } | null)?.file)).toBe(false)
  await wrong.close()
})

test('interactive and option-like destinations never start a batch master', async () => {
  const { system, calls } = fixture()
  const adapter = createBatchSshPlatform(system)
  await expect(adapter.start('host', true, new AbortController().signal)).rejects.toThrow(
    'Interactive SSH',
  )
  await expect(adapter.start('-host', false, new AbortController().signal)).rejects.toThrow(
    'invalid',
  )
  expect(calls).toHaveLength(0)
})

test('a failed master shutdown retains its control directory', async () => {
  const { system, calls } = fixture()
  const run = system.run
  system.run = async (executable, args, input, signal) =>
    args.includes('exit') ? { status: 1, stdout: '' } : run(executable, args, input, signal)
  const master = await createBatchSshPlatform(system).start(
    'host',
    false,
    new AbortController().signal,
  )
  await expect(master.close()).rejects.toThrow('Could not close the SSH control connection.')
  expect(calls.some((call) => call.executable === 'remove')).toBe(false)
})

test('an SSH process that did not stop retains its control directory', async () => {
  const { system, calls } = fixture()
  system.run = async () => {
    throw new RemoteTransportCleanupError('SSH process did not stop.')
  }
  await expect(
    createBatchSshPlatform(system).start('host', false, new AbortController().signal),
  ).rejects.toBeInstanceOf(RemoteTransportCleanupError)
  expect(calls.some((call) => call.executable === 'remove')).toBe(false)
})

test('a failed startup with unconfirmed master cleanup does not retry that remote', async () => {
  const { system, calls } = fixture()
  const run = system.run
  system.run = async (executable, args, input, signal) => {
    if (args.includes('exit')) return { status: 1, stdout: '' }
    const result = await run(executable, args, input, signal)
    return args.includes('ControlMaster=yes') ? { status: 1, stdout: '' } : result
  }
  let scheduled = 0
  const factory = createSshRemoteFactory(createBatchSshPlatform(system), async () => ({
    version: '1.0.0',
    script: '%VERSION% %PROTOCOL%',
  }))
  const store = createRemoteDaemons(factory, {
    schedule: () => {
      scheduled++
      return () => {}
    },
    random: () => 0,
  })
  const id = 'test-host'
  store.setHosts([{ id, name: 'Host', transport: { kind: 'ssh', destination: 'user@host' } }])
  store.start()
  await store.connect(id)
  await store.connect(id)
  expect(calls.filter((call) => call.args.includes('ControlMaster=yes'))).toHaveLength(1)
  expect(calls.some((call) => call.executable === 'remove')).toBe(false)
  expect(scheduled).toBe(0)
  expect(store.state.hosts[id]?.phase).toBe('error')
  await expect(store.stop()).rejects.toThrow('Could not close a remote connection.')
})

test('losing the SSH master lets the remote workspace reconnect through a new forward', async () => {
  const { system, calls, loseMaster } = fixture()
  const run = system.run
  system.run = async (executable, args, input, signal) => {
    if (args.includes('sh -s')) return { status: 0, stdout: 'fixture\n6000\n' }
    if (args.includes('cancel') && !system.controlExists('control'))
      return { status: 255, stdout: '' }
    return run(executable, args, input, signal)
  }
  let disconnect!: () => void
  let retry!: () => void
  const factory = createSshRemoteFactory(
    createBatchSshPlatform(system),
    async () => ({ version: '1.0.0', script: '%VERSION% %PROTOCOL%' }),
    async () => ({
      client: {} as WakuClient,
      load: async () =>
        ({ type: 'taskState', projects: [], sessions: [] }) as unknown as Extract<
          ResponsePayload,
          { type: 'taskState' }
        >,
      close() {},
      subscribe(_, onDisconnect) {
        disconnect = onDisconnect
        return () => {}
      },
    }),
  )
  const store = createRemoteDaemons(factory, {
    schedule: (callback) => {
      retry = callback
      return () => {}
    },
    random: () => 0,
  })
  store.setHosts([{ id: 'host', name: 'Host', transport: { kind: 'ssh', destination: 'host' } }])
  store.start()
  await store.connect('host')
  expect(store.state.hosts.host?.phase).toBe('connected')
  loseMaster()
  disconnect()
  retry()
  await store.connect('host')
  expect(store.state.hosts.host?.phase).toBe('connected')
  expect(calls.filter((call) => call.args.includes('ControlMaster=yes'))).toHaveLength(2)
  await store.stop()
})

test('a master that exits during forward cancellation releases its directory', async () => {
  const { system, calls, loseMaster } = fixture()
  const run = system.run
  system.run = async (executable, args, input, signal) => {
    if (args.includes('cancel')) {
      loseMaster()
      return { status: 255, stdout: '' }
    }
    return run(executable, args, input, signal)
  }
  const signal = new AbortController().signal
  const master = await createBatchSshPlatform(system).start('host', false, signal)
  const forward = await master.forward(6000, signal)
  await forward.close()
  await master.close()
  expect(calls.at(-1)?.executable).toBe('remove')
})

test('only explicit master creation can prompt or trust a new host key', async () => {
  const { system, calls } = fixture()
  const run = system.run
  const interactive: string[][] = []
  system.run = async (executable, args, input, signal, auth) => {
    if (auth) interactive.push(args)
    return run(executable, args, input, signal)
  }
  const platform = createBatchSshPlatform(system, async () => null)
  const signal = new AbortController().signal
  const background = await platform.start('host', false, signal)
  await background.close()
  const master = await platform.start('host', true, signal)
  await master.run('bootstrap', signal)
  await master.close()
  expect(interactive).toHaveLength(1)
  expect(interactive[0]).toContain('NumberOfPasswordPrompts=1')
  expect(interactive[0]).toContain('StrictHostKeyChecking=accept-new')
  for (const { executable, args } of calls) {
    if (executable !== '/usr/bin/ssh' || args === interactive[0]) continue
    expect(args).toContain('BatchMode=yes')
    expect(args).not.toContain('StrictHostKeyChecking=accept-new')
  }
})

test('cancelled authentication stays host-specific through silent retries until explicit use', async () => {
  const { system } = fixture()
  const run = system.run
  let prompts = 0
  system.run = async (executable, args, input, signal, auth) => {
    if (!args.includes('ControlMaster=yes')) return run(executable, args, input, signal)
    if (auth) await auth.ask('Password:', signal)
    return { status: 255, stdout: '' }
  }
  const platform = createBatchSshPlatform(system, async () => (++prompts === 1 ? null : 'wrong'))
  const store = createRemoteDaemons(
    createSshRemoteFactory(platform, async () => ({
      version: '0.18.0',
      script: 'version=%VERSION% protocol=%PROTOCOL%',
    })),
  )
  store.setHosts(
    ['first', 'second'].map((id) => ({
      id,
      name: id,
      transport: { kind: 'ssh' as const, destination: id },
    })),
  )
  await store.connect('first', true)
  await store.connect('first')
  await store.connect('second')
  expect(prompts).toBe(1)
  expect(store.state.hosts.first?.needsAuth).toBe(true)
  expect(store.state.hosts.first?.error).toBeNull()
  expect(store.state.hosts.second?.phase).toBe('error')
  await store.connect('first', true)
  expect(prompts).toBe(2)
  expect(store.state.hosts.first?.needsAuth).toBe(false)
  expect(store.state.hosts.first?.phase).toBe('error')
  await store.stop()
})
