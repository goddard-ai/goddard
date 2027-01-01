import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { TerminalSession } from './terminal-session'

test('standalone terminals open without claiming a task owner', async () => {
  let command: unknown
  const client = {
    subscribe: () => () => {},
    request: async (value: unknown) => {
      command = value
      return { type: 'ack' }
    },
    notify: async () => {},
  } as unknown as WakuClient
  const terminal = new TerminalSession(client, 'terminal', undefined, '/home/alec', {
    output() {},
    exit() {},
    error() {},
  })
  await terminal.open(80, 24)
  expect(JSON.parse(JSON.stringify(command))).toEqual({
    type: 'openTerminal',
    cwd: '/home/alec',
    cols: 80,
    rows: 24,
  })
  await terminal.close()
})

test('task terminals carry their owning task to the daemon', async () => {
  let command: unknown
  const client = {
    subscribe: () => () => {},
    request: async (value: unknown) => {
      command = value
      return { type: 'ack' }
    },
    notify: async () => {},
  } as unknown as WakuClient
  const terminal = new TerminalSession(client, 'terminal', 'task-id', '/worktree', {
    output() {},
    exit() {},
    error() {},
  })
  await terminal.open(80, 24)
  expect(command).toMatchObject({ type: 'openTerminal', owner: 'task-id', cwd: '/worktree' })
  await terminal.close()
})

test('reconnecting claims the existing PTY without opening a replacement', async () => {
  const calls: string[] = []
  let connection!: (state: 'connected' | 'disconnected') => void
  const client = {
    connected: true,
    subscribe: () => () => {},
    subscribeConnectionState: (listener: typeof connection) => {
      connection = listener
      listener('connected')
      return () => {}
    },
    request: async (command: { type: string }) => {
      calls.push(command.type)
      return { type: 'ack' }
    },
    notify: async (command: { type: string }) => {
      calls.push(command.type)
    },
  } as unknown as WakuClient
  const terminal = new TerminalSession(client, 'terminal', 'task', '/work', {
    output() {},
    exit() {},
    error() {},
    reset: async () => {
      calls.push('reset')
    },
  })
  await terminal.open(80, 24)
  connection('disconnected')
  connection('connected')
  await terminal.write(new Uint8Array([97]))
  expect(calls).toEqual(['openTerminal', 'resizeTerminal', 'writeTerminal'])
  await terminal.close()
})

test('a renderer recreated for a new connection only attempts to reattach', async () => {
  const calls: string[] = []
  const client = {
    connected: true,
    subscribe: () => () => {},
    request: async (command: { type: string }) => {
      calls.push(command.type)
      return { type: 'ack' }
    },
    notify: async (command: { type: string }) => {
      calls.push(command.type)
    },
  } as unknown as WakuClient
  const terminal = new TerminalSession(
    client,
    'terminal',
    'task',
    '/work',
    {
      output() {},
      exit() {},
      error() {},
    },
    true,
  )
  await terminal.open(80, 24)
  expect(calls).toEqual(['resizeTerminal'])
  await terminal.close()
})

test('replayed output waits for a successful claim before resetting the screen', async () => {
  const calls: string[] = []
  let connection!: (state: 'connected' | 'disconnected') => void
  let output!: (event: unknown) => void
  let acknowledge!: (value: unknown) => void
  const client = {
    connected: true,
    subscribe: (_id: string, _runtime: string, listener: typeof output) => {
      output = listener
      return () => {}
    },
    subscribeConnectionState: (listener: typeof connection) => {
      connection = listener
      listener('connected')
      return () => {}
    },
    request: (command: { type: string }) =>
      command.type !== 'resizeTerminal'
        ? Promise.resolve({ type: 'ack' })
        : new Promise((resolve) => {
            acknowledge = resolve
          }),
    notify: async () => {},
  } as unknown as WakuClient
  const terminal = new TerminalSession(client, 'terminal', undefined, '/work', {
    output: (bytes) => calls.push(String.fromCharCode(...bytes)),
    exit() {},
    error: (message) => calls.push(message),
    reset: async () => {
      calls.push('reset')
    },
  })
  await terminal.open(80, 24)
  output({ event: { kind: 'terminalOutput', payload: { data: btoa('old') } } })
  connection('disconnected')
  connection('connected')
  output({ event: { kind: 'terminalOutput', payload: { data: btoa('replayed') } } })
  expect(calls).toEqual(['old'])
  acknowledge({ type: 'ack' })
  await terminal.write(new Uint8Array([97]))
  expect(calls).toEqual(['old', 'reset', 'replayed'])
  const emit = (text: string) =>
    output({ event: { kind: 'terminalOutput', payload: { data: btoa(text) } } })
  emit('before')
  for (const frames of [['before:offline', 'live'], ['live:next'], [], ['after']]) {
    connection('disconnected')
    connection('connected')
    if (frames.length === 2) output({ event: { kind: 'terminalError', payload: 'queue full' } })
    for (const frame of frames) emit(frame)
    acknowledge({ type: 'ack' })
    await terminal.write(new Uint8Array([97]))
  }
  expect(calls).toEqual([
    'old',
    'reset',
    'replayed',
    'before',
    'queue full',
    ':offline',
    'live',
    ':next',
    'after',
  ])
  await terminal.close()
})

test('a lost open reply does not close a PTY after reconnection', async () => {
  const calls: string[] = []
  let connection!: (state: 'connected' | 'disconnected') => void
  let rejectOpen!: (reason: Error) => void
  const client = {
    connected: true,
    subscribe: () => () => {},
    subscribeConnectionState: (listener: typeof connection) => {
      connection = listener
      listener('connected')
      return () => {}
    },
    request: (command: { type: string }) => {
      calls.push(command.type)
      if (command.type === 'openTerminal')
        return new Promise((_resolve, reject) => {
          rejectOpen = reject
        })
      return Promise.resolve({ type: 'ack' })
    },
    notify: async (command: { type: string }) => {
      calls.push(command.type)
    },
  } as unknown as WakuClient
  const terminal = new TerminalSession(client, 'terminal', 'task', '/work', {
    output() {},
    exit() {},
    error() {},
    reset: async () => {},
  })
  const opening = terminal.open(80, 24)
  connection('disconnected')
  connection('connected')
  rejectOpen(new Error('connection lost'))
  await expect(opening).rejects.toThrow('connection lost')
  await terminal.write(new Uint8Array([97]))
  expect(calls).toEqual(['openTerminal', 'resizeTerminal', 'writeTerminal'])
  await terminal.close()
})

test('closing during terminal startup closes the PTY once it opens', async () => {
  let resolve!: (value: unknown) => void
  const requests: string[] = []
  const client = {
    subscribe: () => () => requests.push('unsubscribe'),
    request: (command: { type: string }) => {
      if (command.type === 'closeTerminal') {
        requests.push(command.type)
        return Promise.resolve({ type: 'ack' })
      }
      return new Promise((done) => {
        resolve = done
      })
    },
    notify: async (command: { type: string }) => {
      requests.push(command.type)
    },
  } as unknown as WakuClient
  const terminal = new TerminalSession(client, 'terminal', 'task', '/work', {
    output() {},
    exit() {},
    error() {},
  })
  const open = terminal.open(80, 24)
  const close = terminal.close()
  resolve({ type: 'ack' })
  await Promise.all([open, close])
  expect(requests).toEqual(['unsubscribe', 'closeTerminal'])
})

test('a restored terminal retries a failed close before its view opens', async () => {
  let closes = 0
  const client = {
    async request(command: { type: string }) {
      expect(command.type).toBe('closeTerminal')
      if (++closes === 1) throw new Error('connection lost')
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const terminal = new TerminalSession(client, 'terminal', 'task', '/work', {
    output() {},
    exit() {},
    error() {},
  }, true)

  await expect(terminal.close()).rejects.toThrow('connection lost')
  await terminal.close()
  await terminal.close()
  expect(closes).toBe(2)
})

test('detaching during startup does not close a shell for the replacement client', async () => {
  let rejectOpen!: (cause: Error) => void
  const calls: string[] = []
  const client = {
    connected: true,
    subscribe: () => () => {},
    request: (command: { type: string }) => {
      calls.push(command.type)
      return new Promise((_resolve, reject) => {
        rejectOpen = reject
      })
    },
  } as unknown as WakuClient
  const terminal = new TerminalSession(client, 'terminal', 'task', '/work', {
    output() {},
    exit() {},
    error() {},
  })
  const opening = terminal.open(80, 24)
  terminal.detach()
  rejectOpen(new Error('connection replaced'))
  await expect(opening).rejects.toThrow('connection replaced')
  expect(calls).toEqual(['openTerminal'])
})

test('a failed open response still attempts to close a possibly opened PTY', async () => {
  const requests: string[] = []
  const client = {
    subscribe: () => () => {},
    request: async (command: { type: string }) => {
      if (command.type === 'openTerminal') throw new Error('connection lost')
      requests.push(command.type)
      return { type: 'ack' }
    },
    notify: async (command: { type: string }) => {
      requests.push(command.type)
    },
  } as unknown as WakuClient
  const terminal = new TerminalSession(client, 'terminal', 'task', '/work', {
    output() {},
    exit() {},
    error() {},
  })
  await expect(terminal.open(80, 24)).rejects.toThrow('connection lost')
  await terminal.close()
  expect(requests).toEqual(['closeTerminal'])
})

test('unexpected startup replies do not enable terminal input and trigger cleanup', async () => {
  const calls: string[] = []
  const client = {
    subscribe: () => () => {},
    request: async (command: { type: string }) => {
      calls.push(command.type)
      return command.type === 'openTerminal' ? { type: 'settings' } : { type: 'ack' }
    },
    notify: async (command: { type: string }) => calls.push(command.type),
  } as unknown as WakuClient
  const terminal = new TerminalSession(client, 'terminal', 'task', '/work', {
    output() {},
    exit() {},
    error() {},
  })
  await expect(terminal.open(80, 24)).rejects.toThrow('did not confirm terminal startup')
  await expect(terminal.write(new Uint8Array([97]))).rejects.toThrow('did not confirm')
  await terminal.close()
  expect(calls).toEqual(['openTerminal', 'closeTerminal'])
})

test('terminal dimensions are valid wire integers on open and resize', async () => {
  const commands: Array<Record<string, unknown>> = []
  const client = {
    subscribe: () => () => {},
    request: async (command: Record<string, unknown>) => {
      commands.push(command)
      return { type: 'ack' }
    },
    notify: async (command: Record<string, unknown>) => {
      commands.push(command)
    },
  } as unknown as WakuClient
  const terminal = new TerminalSession(client, 'terminal', 'task', '/work', {
    output() {},
    exit() {},
    error() {},
  })
  await expect(terminal.open(Number.NaN, 24)).rejects.toThrow('finite')
  await terminal.open(0, 70000)
  await terminal.resize(123.9, 0)
  await expect(terminal.resize(Infinity, 24)).rejects.toThrow('finite')
  expect(commands).toEqual([
    { type: 'openTerminal', cwd: '/work', cols: 1, rows: 65535, owner: 'task' },
    { type: 'resizeTerminal', cols: 123, rows: 1 },
  ])
})

test('a second reconnect retires stale writes and claims the latest offline dimensions', async () => {
  let connection!: (state: 'connected' | 'disconnected') => void
  let rejectFirst!: (cause: Error) => void
  let output!: (event: unknown) => void
  const rendered: string[] = []
  const emit = (text: string) =>
    output({ event: { kind: 'terminalOutput', payload: { data: btoa(text) } } })
  const claims: unknown[] = []
  const writes: string[] = []
  const errors: string[] = []
  const client = {
    subscribe: (_id: string, _runtime: string, listener: typeof output) => {
      output = listener
      return () => {}
    },
    subscribeConnectionState: (listener: typeof connection) => {
      connection = listener
      return () => {}
    },
    request: async (command: { type: string }) => {
      if (command.type === 'resizeTerminal') {
        claims.push(command)
        if (claims.length === 1)
          return new Promise((_, reject) => {
            rejectFirst = reject
          })
      }
      return { type: 'ack' }
    },
    notify: async ({ data }: { data: string }) => {
      writes.push(atob(data))
    },
  } as unknown as WakuClient
  const terminal = new TerminalSession(client, 'terminal', undefined, '/work', {
    output: (bytes) => rendered.push(String.fromCharCode(...bytes)),
    exit() {},
    error: (message) => errors.push(message),
  })
  await terminal.open(80, 24)
  connection('disconnected')
  connection('connected')
  emit('first')
  emit('live')
  const oldWrite = terminal.write(new Uint8Array([97]))
  connection('disconnected')
  await terminal.resize(123, 45)
  await terminal.write(new Uint8Array([98]))
  connection('connected')
  emit('live:second')
  rejectFirst(new Error('old connection lost'))
  await oldWrite
  await terminal.write(new Uint8Array([99]))
  expect(claims).toEqual([
    { type: 'resizeTerminal', cols: 80, rows: 24 },
    { type: 'resizeTerminal', cols: 123, rows: 45 },
  ])
  expect(rendered).toEqual(['first', 'live', ':second'])
  expect(writes).toEqual(['c'])
  expect(errors).toEqual([])
  await terminal.close()
})

test('a daemon restart ends a missing PTY once without opening a replacement', async () => {
  const { WakuRpcError } = await import('@waku/client')
  for (const resume of [true, false]) {
    let connection!: (state: 'connected' | 'disconnected') => void
    const calls: string[] = []
    const client = {
      subscribe: () => () => {},
      subscribeConnectionState: (listener: typeof connection) => {
        connection = listener
        return () => {}
      },
      request: async ({ type }: { type: string }) => {
        calls.push(type)
        if (type === 'resizeTerminal')
          throw new WakuRpcError('daemon terminal terminal is not running')
        return { type: 'ack' }
      },
      notify: async () => {
        calls.push('write')
      },
    } as unknown as WakuClient
    const terminal = new TerminalSession(
      client,
      'terminal',
      undefined,
      '/work',
      {
        output() {},
        exit() {
          calls.push('exit')
        },
        error: (message) => calls.push(message),
      },
      resume,
    )
    await terminal.open(80, 24)
    connection('disconnected')
    connection('connected')
    await terminal.write(new Uint8Array([97]))
    connection('disconnected')
    connection('connected')
    expect(calls).toEqual([...(resume ? [] : ['openTerminal']), 'resizeTerminal', 'exit'])
    await terminal.close()
  }
})

for (const resume of [true, false]) {
  test(`a timed-out ${resume ? 'restore keeps output on reconnect' : 'startup cannot reclaim a closed terminal'}`, async () => {
    const requests: string[] = []
    const output: string[] = []
    const recovered: string[] = []
    let state: ((state: 'connected' | 'disconnected') => void) | undefined
    let listener: ((event: unknown) => void) | undefined
    function emit(text: string) {
      listener?.({ event: { kind: 'terminalOutput', payload: { data: btoa(text) } } })
    }
    const client = {
      connected: true,
      subscribe(_task: string, _runtime: string, next: typeof listener) {
        listener = next
        return () => {
          listener = undefined
        }
      },
      subscribeConnectionState(next: typeof state) {
        state = next
        return () => {
          state = undefined
        }
      },
      async request({ type }: { type: string }) {
        requests.push(type)
        if (requests.length === 1) throw new Error('timeout')
        if (type === 'resizeTerminal') emit('live:offline')
        return { type: 'ack' }
      },
      async notify({ type }: { type: string }) {
        requests.push(type)
      },
    } as unknown as WakuClient
    const terminal = new TerminalSession(
      client,
      'terminal',
      'task',
      '/work',
      {
        output: (bytes) => output.push(String.fromCharCode(...bytes)),
        exit() {},
        error() {},
        recovered: (message) => recovered.push(message),
      },
      resume,
    )
    await expect(terminal.open(80, 24)).rejects.toThrow('timeout')
    const old = terminal.inputEpoch
    emit('tail')
    emit('live')
    state?.('disconnected')
    state?.('connected')
    if (resume) {
      await terminal.write(Uint8Array.of(1), old)
      await terminal.write(Uint8Array.of(2))
      emit('after')
      expect(output).toEqual(['tail', 'live', ':offline', 'after'])
      expect(requests).toEqual(['resizeTerminal', 'resizeTerminal', 'writeTerminal'])
    } else {
      expect(requests).toEqual(['openTerminal', 'closeTerminal'])
      expect(output).toEqual([])
    }
    expect(recovered).toEqual(resume ? ['timeout'] : [])
    await terminal.close()
    expect(listener).toBeUndefined()
    expect(state).toBeUndefined()
    expect(requests.filter((type) => type === 'closeTerminal')).toHaveLength(1)
  })
}

test('a late terminal tail after a reconnect timeout skips painted bytes and starts a new window', async () => {
  let connection!: (state: 'connected' | 'disconnected') => void
  let listen!: (event: unknown) => void
  const emit = (text: string) =>
    listen({ event: { kind: 'terminalOutput', payload: { data: btoa(text) } } })
  let claims = 0
  const writes: string[] = []
  const client = {
    connected: true,
    subscribe(_id: string, _runtime: string, listener: typeof listen) {
      listen = listener
      return () => {}
    },
    subscribeConnectionState(listener: typeof connection) {
      connection = listener
      return () => {}
    },
    async notify({ data }: { data: string }) {
      writes.push(atob(data))
    },
    async request({ type }: { type: string }) {
      if (type === 'resizeTerminal') {
        if (++claims === 1) throw new Error('claim timed out')
        emit('live:next')
      }
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const screen: string[] = []
  const tails: string[] = []
  const terminal = new TerminalSession(client, 'terminal', undefined, '/work', {
    output: (bytes, replay) =>
      screen.push((replay ? 'tail ' : 'live ') + String.fromCharCode(...bytes)),
    drained: (bytes) => tails.push(String.fromCharCode(...bytes)),
    error: (message) => screen.push(message),
    reset: async () => {
      screen.push('reset')
    },
    exit() {},
  })
  await terminal.open(80, 24)
  emit('painted')
  connection('disconnected')
  connection('connected')
  await expect(terminal.pendingAttachment!).rejects.toThrow('claim timed out')
  emit('painted:offline')
  expect(terminal.attached).toBeFalse()
  const stale = terminal.inputEpoch
  await expect(terminal.write(Uint8Array.of(65))).rejects.toThrow('claim timed out')
  emit('live')
  connection('disconnected')
  connection('connected')
  await terminal.pendingAttachment
  await terminal.write(Uint8Array.of(66), stale)
  await terminal.write(Uint8Array.of(67))
  expect(writes).toEqual(['C'])
  expect(tails).toEqual(['painted:offline', 'live:next'])
  expect(screen).toEqual(['live painted', 'claim timed out', 'tail :offline', 'live live', 'tail :next'])
  await terminal.close()
})
