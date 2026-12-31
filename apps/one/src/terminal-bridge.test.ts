import { subscribeWorkspaceInvalidation } from './workspace-invalidation'
import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { TerminalBridge } from './terminal-bridge'

test('terminal bridge waits for the renderer and preserves input and resize order', async () => {
  const calls: Array<{ type: string; data?: string }> = []
  let resolveOpen!: (value: unknown) => void
  const client = {
    subscribe: () => () => {},
    request: (command: { type: string }) => {
      calls.push(command)
      if (command.type === 'closeTerminal') return Promise.resolve({ type: 'ack' })
      return new Promise((resolve) => {
        resolveOpen = resolve
      })
    },
    notify: async (command: { type: string; data?: string }) => {
      calls.push(command)
    },
  } as unknown as WakuClient
  const errors: string[] = []
  const bridge = new TerminalBridge(client, 'terminal', 'task', '/work', {
    write: async () => {},
    title() {},
    exit() {},
    error: (message) => errors.push(message),
  })
  bridge.receive({ type: 'input', data: 'ignored' })
  bridge.receive({ type: 'ready', cols: 80, rows: 24 })
  bridge.receive({ type: 'ready', cols: 20, rows: 10 })
  bridge.receive({ type: 'input', data: 'A😀\ud800' })
  bridge.receive({ type: 'mouse', data: '\x1b[M \x80\xff' }, Symbol('stale'))
  bridge.receive({ type: 'mouse', data: '\x1b[M \x80\xff' })
  bridge.receive({ type: 'resize', cols: 100, rows: 30 })
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(calls.map((call) => call.type)).toEqual(['openTerminal'])
  resolveOpen({ type: 'ack' })
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(calls.map((call) => call.type)).toEqual([
    'openTerminal',
    'writeTerminal',
    'writeTerminal',
    'resizeTerminal',
  ])
  expect(calls[1]?.data).toBe(btoa('A\xf0\x9f\x98\x80\xef\xbf\xbd'))
  expect(calls[2]?.data).toBe(btoa('\x1b[M \x80\xff'))
  expect(errors).toEqual([])
  await bridge.close()
  expect(calls.at(-1)?.type).toBe('closeTerminal')
})

test('closing before a queued open does not create a PTY', async () => {
  const calls: string[] = []
  const client = {
    subscribe: () => () => {},
    request: async () => {
      calls.push('open')
      return {}
    },
    notify: async () => {
      calls.push('close')
    },
  } as unknown as WakuClient
  const bridge = new TerminalBridge(client, 'terminal', 'task', '/work', {
    write: async () => {},
    title() {},
    exit() {},
    error() {},
  })
  bridge.receive({ type: 'ready', cols: 80, rows: 24 })
  await bridge.close()
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(calls).toEqual([])
})

test('concurrent close callers wait for the same daemon acknowledgement', async () => {
  let resolveClose!: (response: unknown) => void
  const requests: string[] = []
  const client = {
    request(command: { type: string }) {
      requests.push(command.type)
      return new Promise((resolve) => { resolveClose = resolve })
    },
  } as unknown as WakuClient
  const bridge = new TerminalBridge(client, 'terminal', 'task', '/work', {
    write: async () => {},
    title() {},
    exit() {},
    error() {},
  }, true)
  const first = bridge.close()
  let settled = false
  const second = bridge.close().then(() => { settled = true })
  await Promise.resolve()
  expect(settled).toBe(false)
  expect(requests).toEqual(['closeTerminal'])
  resolveClose({ type: 'ack' })
  await Promise.all([first, second])
  expect(settled).toBe(true)
})

test('terminal shortcut messages are restricted and ignored after close', async () => {
  const client = {} as WakuClient
  const shortcuts: string[] = []
  const focus: boolean[] = []
  const escapes: string[] = []
  const bridge = new TerminalBridge(client, 'terminal', undefined, '/work', {
    write: async () => {},
    title() {},
    exit() {},
    error() {},
    shortcut: (shortcut) => shortcuts.push(shortcut),
    focus: (focused) => focus.push(focused),
    escape: (action) => escapes.push(action),
  })
  bridge.receive({ type: 'shortcut', shortcut: 'close' })
  bridge.receive({ type: 'shortcut', shortcut: 'close-docked' })
  bridge.receive({ type: 'shortcut', shortcut: 'cycle' })
  bridge.receive({ type: 'shortcut', shortcut: 'focus' })
  bridge.receive({ type: 'shortcut', shortcut: 'palette' })
  bridge.receive({ type: 'shortcut', shortcut: 'finder' })
  bridge.receive({ type: 'shortcut', shortcut: 'maximize' })
  bridge.receive({ type: 'shortcut', shortcut: 'split' })
  bridge.receive({ type: 'shortcut', shortcut: 'split-down' })
  bridge.receive({ type: 'shortcut', shortcut: 'new' })
  bridge.receive({ type: 'shortcut', shortcut: 'stop-task' })
  bridge.receive({ type: 'shortcut', shortcut: 'sidebar' })
  bridge.receive({ type: 'shortcut', shortcut: 'right' })
  bridge.receive({ type: 'shortcut', shortcut: 'git' })
  bridge.receive({ type: 'shortcut', shortcut: 'save' })
  bridge.receive({ type: 'shortcut', shortcut: 'run-script' })
  bridge.receive({ type: 'shortcut', shortcut: 'newTask' })
  bridge.receive({ type: 'shortcut', shortcut: 'newTaskIn' })
  bridge.receive({ type: 'shortcut', shortcut: 'newProject' })
  bridge.receive({ type: 'shortcut', shortcut: 'focusComposer' })
  bridge.receive({ type: 'shortcut', shortcut: 'usage' })
  bridge.receive({ type: 'shortcut', shortcut: 'modelPicker' })
  const navigation = ['back', 'next', 'latest-unseen', 'park', 'unread', 'archive', 'sidebar.9',
    'branch-open', 'branch-cycle', 'branch-release', 'workspace-up', 'workspace-cancel',
    'access-cycle', 'access-open', 'access-release', 'access-cancel', 'access-up', 'access-down', 'environment-open',
    'switch-forward', 'switch-backward', 'switch-first', 'switch-last', 'switch-cancel', 'switch-confirm']
  for (const shortcut of [...navigation, 'sidebar.0', 'sidebar.10', 'pin', 'previous-turn', 'forward', 'switch-archive', 'workspace-push', 'branch-commit', 'toString'])
    bridge.receive({ type: 'shortcut', shortcut })
  bridge.receive({ type: 'shortcut', shortcut: 'other' })
  bridge.receive({ type: 'focus', focused: true })
  bridge.receive({ type: 'focus', focused: 'yes' })
  bridge.receive({ type: 'escape', action: 'arm', deadline: 1000 })
  bridge.receive({ type: 'escape', action: 'hide' })
  bridge.receive({ type: 'escape', action: 'other' })
  await bridge.close()
  bridge.receive({ type: 'shortcut', shortcut: 'close' })
  bridge.receive({ type: 'focus', focused: false })
  bridge.receive({ type: 'escape', action: 'clear', deadline: 1000 })
  expect(shortcuts).toEqual(['close', 'close-docked', 'cycle', 'focus', 'palette', 'finder', 'maximize', 'split', 'split-down', 'new', 'stop-task', 'sidebar', 'right', 'git', 'save', 'run-script', 'newTask', 'newTaskIn', 'newProject', 'focusComposer', 'usage', 'modelPicker', ...navigation])
  expect(focus).toEqual([true])
  expect(escapes).toEqual(['arm', 'hide'])
})

test('terminal output reports titles while forwarding the original bytes', async () => {
  let output!: (event: unknown) => void
  const client = {
    subscribe: (_id: string, _runtime: string, listener: typeof output) => {
      output = listener
      return () => {}
    },
    request: async () => ({ type: 'ack' }),
  } as unknown as WakuClient
  const titles: string[] = []
  const forwarded: string[] = []
  const shellEvents: string[] = []
  const bridge = new TerminalBridge(client, 'terminal', undefined, '/work', {
    write: async (data) => {
      forwarded.push(atob(data))
    },
    title: (title) => titles.push(title),
    shellEvent: (event) => shellEvents.push(event.type),
    exit() {},
    error() {},
  })
  bridge.receive({ type: 'ready', cols: 80, rows: 24 })
  await new Promise((resolve) => setTimeout(resolve, 0))
  for (const data of ['before\x1b]2;Build', 'ing\x07after\x1b]2;goddard-shell:begin\x07'])
    output({ event: { kind: 'terminalOutput', payload: { data: btoa(data) } } })
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(titles).toEqual(['Building'])
  expect(shellEvents).toEqual(['begin'])
  expect(forwarded.join('')).toBe('before\x1b]2;Building\x07after\x1b]2;goddard-shell:begin\x07')
  await bridge.close()
})

test('a failed renderer reset preserves all output buffered during reconnect', async () => {
  let output!: (event: unknown) => void
  let connection!: (state: string) => void
  let rejectReset!: (cause: Error) => void
  const client = {
    subscribe: (_id: string, _runtime: string, listener: typeof output) => {
      output = listener
      return () => {}
    },
    subscribeConnectionState: (listener: typeof connection) => {
      connection = listener
      return () => {}
    },
    request: async () => ({ type: 'ack' }),
  } as unknown as WakuClient
  const written: string[] = []
  const errors: string[] = []
  const bridge = new TerminalBridge(client, 'terminal', undefined, '/work', {
    write: async (data) => {
      written.push(atob(data))
    },
    title() {},
    exit() {},
    error: (message) => errors.push(message),
    reset: () =>
      new Promise((_resolve, reject) => {
        rejectReset = reject
      }),
  })
  bridge.receive({ type: 'ready', cols: 80, rows: 24 })
  await new Promise((resolve) => setTimeout(resolve, 0))
  output({ event: { kind: 'terminalOutput', payload: { data: btoa('old') } } })
  connection('disconnected')
  connection('connected')
  output({ event: { kind: 'terminalOutput', payload: { data: btoa('tail') } } })
  await new Promise((resolve) => setTimeout(resolve, 0))
  for (const data of ['first', 'second'])
    output({ event: { kind: 'terminalOutput', payload: { data: btoa(data) } } })
  rejectReset(new Error('renderer reset failed'))
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(written).toEqual(['old', 'tail', 'first', 'second'])
  expect(errors).toEqual(['renderer reset failed'])
  await bridge.close().catch(() => {})
})

test('a slow checkout lookup allows typing and never cancels the new input', async () => {
  const writes: string[] = []
  const errors: string[] = []
  let resolveMetadata!: (value: unknown) => void
  const client = {
    subscribe: () => () => {},
    request: async ({ operation }: { operation?: { type: string } }) => {
      if (!operation) return { type: 'ack' }
      if (operation.type === 'inspectBranchMetadata')
        return new Promise((resolve) => {
          resolveMetadata = resolve
        })
      return {
        type: 'workspace',
        result: { type: 'repoWorktrees', entries: [{ isMain: true, path: '/main' }] },
      }
    },
    notify: async ({ data }: { data: string }) => {
      writes.push(atob(data))
    },
  } as unknown as WakuClient
  const bridge = new TerminalBridge(client, 'terminal', 'task', '/work', {
    write: async () => {},
    title() {},
    exit() {},
    error: (message) => errors.push(message),
  })
  bridge.receive({ type: 'ready', cols: 80, rows: 24 })
  bridge.navigate('primary', async () => 'plain')
  bridge.receive({ type: 'input', data: 'pwd' })
  await Bun.sleep(0)
  expect(writes).toEqual(['pwd'])
  resolveMetadata({
    type: 'workspace',
    result: { type: 'branchMetadata', snapshot: { repository: '/work' } },
  })
  await Bun.sleep(0)
  expect(errors[0]).toContain('input changed')
  expect(writes).toEqual(['pwd'])
  await bridge.close()
})

test('queued keys and pending checkout changes cannot cross a disconnect', async () => {
  let connection!: (state: 'connected' | 'disconnected') => void
  let resolveMetadata!: (value: unknown) => void
  const signals: string[] = []
  const errors: string[] = []
  const writes: string[] = []
  const client = {
    subscribe: () => () => {},
    subscribeConnectionState: (listener: typeof connection) => {
      connection = listener
      return () => {}
    },
    request: async ({ operation }: { operation?: { type: string } }) => {
      if (!operation) return { type: 'ack' }
      if (operation.type === 'inspectBranchMetadata')
        return new Promise((resolve) => {
          resolveMetadata = resolve
        })
      return {
        type: 'workspace',
        result: { type: 'repoWorktrees', entries: [{ isMain: true, path: '/main' }] },
      }
    },
    notify: async ({ data }: { data: string }) => {
      writes.push(atob(data))
    },
  } as unknown as WakuClient
  const bridge = new TerminalBridge(client, 'terminal', 'task', '/work', {
    write: async () => {},
    title() {},
    shellEvent: event => signals.push(event.type),
    exit() {},
    error: (message) => errors.push(message),
  })
  bridge.receive({ type: 'ready', cols: 80, rows: 24 })
  await Bun.sleep(0)
  bridge.receive({ type: 'input', data: 'old' })
  connection('disconnected')
  expect(signals).toEqual(['disconnected'])
  bridge.receive({ type: 'input', data: 'offline' })
  connection('connected')
  await Bun.sleep(0)
  bridge.navigate('primary', async () => 'plain')
  connection('disconnected')
  connection('connected')
  resolveMetadata({
    type: 'workspace',
    result: { type: 'branchMetadata', snapshot: { repository: '/work' } },
  })
  await Bun.sleep(0)
  bridge.receive({ type: 'input', data: 'fresh' })
  await Bun.sleep(0)
  expect(writes).toEqual(['fresh'])
  expect(errors).toEqual([])
  await bridge.close()
})

test('delayed WebKit messages keep their arrival connection even before renderer startup', async () => {
  let connection!: (state: 'connected' | 'disconnected') => void
  const calls: string[] = []
  const client = {
    subscribe: () => () => {},
    subscribeConnectionState(listener: typeof connection) {
      connection = listener
      listener('connected')
      return () => { calls.push('unsubscribed') }
    },
    async request({ type }: { type: string }) {
      calls.push(type)
      return { type: 'ack' }
    },
    async notify({ type, data }: { type: string; data?: string }) {
      calls.push(data ? atob(data) : type)
    },
  } as unknown as WakuClient
  const bridge = new TerminalBridge(client, 'terminal', 'task', '/work', {
    write: async () => {},
    title() {},
    exit() {},
    error: message => calls.push(message),
  })
  // Reading the frame, body or earlier clipboard message can take several turns.
  const beforeReady = bridge.inputEpoch
  connection('disconnected')
  connection('connected')
  expect(calls).toEqual([])
  bridge.receive({ type: 'ready', cols: 80, rows: 24 }, beforeReady)
  bridge.receive({ type: 'input', data: 'stale before startup' }, beforeReady)
  await Bun.sleep(0)
  const old = bridge.inputEpoch
  const review = bridge.commandTarget(old)!
  expect(review.current()).toBeTrue()
  connection('disconnected')
  const offline = bridge.inputEpoch
  connection('connected')
  await Bun.sleep(0)
  expect(() => review.insert('old command')).toThrow('input changed')
  const newReview = bridge.commandTarget(bridge.inputEpoch)!
  bridge.receive({ type: 'input', data: 'old paste\r' }, old)
  bridge.receive({ type: 'input', data: 'offline key' }, offline)
  bridge.receive({ type: 'resize', cols: 90, rows: 32 }, offline)
  bridge.receive({ type: 'input', data: 'fresh' }, bridge.inputEpoch)
  expect(() => newReview.insert('late command')).toThrow('input changed')
  await Bun.sleep(0)
  bridge.detach()
  expect(calls).toEqual(['openTerminal', 'resizeTerminal', 'resizeTerminal', 'fresh', 'unsubscribed'])
})

test('checkout waits for WebKit messages and cancels only when queued input arrives', async () => {
  const writes: string[] = []
  const errors: string[] = []
  const client = {
    subscribe: () => () => {},
    async request({ operation, data }: { data?: string; operation?: { type: string } }) {
      if (data) writes.push(atob(data))
      if (!operation) return { type: 'ack' }
      return {
        type: 'workspace',
        result: operation.type === 'inspectBranchMetadata'
          ? { type: 'branchMetadata', snapshot: { repository: '/work' } }
          : { type: 'repoWorktrees', entries: [{ isMain: true, path: '/main' }] },
      }
    },
    async notify({ data }: { data?: string }) {
      if (data) writes.push(atob(data))
    },
  } as unknown as WakuClient
  let messages = Promise.resolve()
  const bridge = new TerminalBridge(client, 'terminal', 'task', '/work', {
    write: async () => {},
    title() {},
    exit() {},
    error: message => errors.push(message),
    pendingMessages: () => messages,
  })
  bridge.receive({ type: 'ready', cols: 80, rows: 24 })
  const review = bridge.commandTarget(bridge.inputEpoch)!
  await expect(review.mode(async () => {
    messages = Bun.sleep(0).then(() => bridge.receive({ type: 'input', data: 'pending' }))
    return 'plain'
  })).rejects.toThrow('input changed')
  expect(review.current()).toBeFalse()
  await Bun.sleep(0)
  expect(writes.splice(0)).toEqual(['pending'])
  for (const input of [true, false]) {
    let release!: () => void
    const delayed = new Promise<void>(resolve => { release = resolve })
    const epoch = bridge.inputEpoch
    bridge.navigate('primary', async () => {
      messages = delayed.then(() => {
        bridge.receive({ type: 'focus', focused: true }, epoch)
        // A second message arrives while the first one is being decoded.
        messages = Bun.sleep(0).then(() => {
          bridge.receive(
            input ? { type: 'input', data: 'pwd\r' } : { type: 'resize', cols: 90, rows: 32 },
            epoch,
          )
        })
      })
      return 'plain'
    })
    await Bun.sleep(0)
    expect(writes).toEqual([])
    release()
    await messages
    await messages
    await Bun.sleep(0)
    if (input) {
      expect(writes.splice(0)).toEqual(['pwd\r'])
      expect(errors).toHaveLength(1)
      expect(errors[0]).toContain('input changed')
    } else {
      expect(writes).toEqual(['\x03', "cd -- '/main'", '\r'])
      expect(errors).toHaveLength(1)
    }
  }
  await bridge.close()
})

test('replacement SSH renderer rejects a delayed input token from the prior client', async () => {
  const writes: string[] = []
  const signals: string[] = []
  const renderer = (resume: boolean) => new TerminalBridge({
    subscribe: () => () => {},
    request: async () => ({ type: 'ack' }),
    notify: async ({ data }: { data: string }) => { writes.push(atob(data)) },
  } as unknown as WakuClient, 'same-pty', 'task', '/work', {
    write: async () => {},
    title() {},
    shellEvent: event => signals.push(event.type),
    exit() {},
    error: message => { throw new Error(message) },
  }, resume)
  const first = renderer(false)
  first.receive({ type: 'ready', cols: 80, rows: 24 })
  await Bun.sleep(0)
  const prior = first.inputEpoch
  first.detach()
  const replacement = renderer(true)
  replacement.receive({ type: 'ready', cols: 80, rows: 24 })
  replacement.receive({ type: 'input', data: 'old paste\r' }, prior)
  replacement.receive({ type: 'input', data: 'fresh' })
  await Bun.sleep(0)
  await replacement.close()
  expect(writes).toEqual(['fresh'])
  expect(signals).toEqual(['disconnected'])
})

for (const scenario of [
  'live', 'reconnect', 'detach', 'empty replay', 'lost reply', 'live error', 'replayed error',
] as const) {
  test(`terminal events follow renderer writes during ${scenario}`, async () => {
    let emit!: (event: unknown) => void
    let connection!: (state: 'connected' | 'disconnected') => void
    const claim = Promise.withResolvers<{ type: 'ack' }>()
    const renderer = Promise.withResolvers<void>()
    const calls: string[] = []
    const client = {
      subscribe: (_id: string, _runtime: string, listener: typeof emit) => {
        emit = listener
        return () => {}
      },
      subscribeConnectionState: (listener: typeof connection) => {
        connection = listener
        return () => {}
      },
      request: async ({ type }: { type: string }) =>
        type === 'resizeTerminal' ? claim.promise : { type: 'ack' },
      notify: async ({ type }: { type: string }) => calls.push(type),
    } as unknown as WakuClient
    const bridge = new TerminalBridge(client, 'terminal', undefined, '/work', {
      write: async (data) => {
        await renderer.promise
        calls.push(atob(data))
      },
      title() {},
      exit: () => calls.push('exit'),
      error: (message) => calls.push(message),
    })
    const tick = () => new Promise((resolve) => setTimeout(resolve, 0))
    bridge.receive({ type: 'ready', cols: 80, rows: 24 })
    await tick()
    if (scenario !== 'live' && scenario !== 'live error') {
      connection('disconnected')
      connection('connected')
    }
    if (scenario !== 'empty replay') {
      for (const text of ['tail', 'final'])
        emit({ event: { kind: 'terminalOutput', payload: { data: btoa(text) } } })
    }
    const error = scenario === 'live error' || scenario === 'replayed error'
    if (error) {
      emit({ event: { kind: 'terminalError', payload: 'terminal failure' } })
      // Queue admission errors also use terminalError and do not end a PTY.
      emit({ event: { kind: 'terminalOutput', payload: { data: btoa('later') } } })
    } else {
      emit({ event: { kind: 'terminalExited' } })
      emit({ event: { kind: 'terminalExited' } })
      bridge.receive({ type: 'input', data: 'ignored' })
    }
    await tick()
    expect(calls).toEqual([])
    if (scenario === 'lost reply') {
      connection('disconnected')
      connection('connected')
      claim.reject(new Error('lost reply'))
    } else claim.resolve({ type: 'ack' })
    await tick()
    if (scenario === 'detach') bridge.detach()
    if (scenario !== 'empty replay') expect(calls).toEqual([])
    renderer.resolve()
    await tick()
    if (scenario === 'detach') expect(calls).toEqual(['tail'])
    else if (scenario === 'empty replay') expect(calls).toEqual(['exit'])
    else if (error) expect(calls).toEqual(['tail', 'final', 'terminal failure', 'later'])
    else expect(calls).toEqual(['tail', 'final', 'exit'])
    bridge.detach()
  })
}

test('shell completions refresh the task and checkout even when both markers arrive in one chunk', async () => {
  let output!: (event: unknown) => void
  const client = {
    subscribe: (_id: string, _runtime: string, listener: typeof output) => {
      output = listener
      return () => {}
    },
    request: async () => ({ type: 'ack' }),
  } as unknown as WakuClient
  const refreshed: string[] = []
  const unwatch = [
    subscribeWorkspaceInvalidation(client, 'task', () => refreshed.push('task'), '/root'),
    subscribeWorkspaceInvalidation(client, 'other', () => refreshed.push('shared'), '/work'),
    subscribeWorkspaceInvalidation(client, 'outside', () => refreshed.push('outside'), '/other'),
  ]
  const bridge = new TerminalBridge(client, 'terminal', 'task', '/work', {
    write: async () => {}, title() {}, exit() {}, error() {},
  })
  function emit(...markers: string[]) {
    const bytes = markers.map(value => '\x1b]2;goddard-' + value + '\x07').join('')
    output({ event: { kind: 'terminalOutput', payload: { data: btoa(bytes) } } })
  }
  try {
    bridge.receive({ type: 'ready', cols: 80, rows: 24 })
    await Bun.sleep(0)
    emit('shell:end:0')
    expect(refreshed).toEqual([])
    emit('shell:begin', 'shell:end:1', 'shell:end:0')
    expect(refreshed).toEqual(['task', 'shared'])
    emit('shell:begin', 'shell:end:0', 'command-exit:0')
    expect(refreshed).toEqual(['task', 'shared', 'task', 'shared'])
  } finally {
    for (const stop of unwatch) stop()
    await bridge.close()
  }
})

test('replacement checkout honors the last busy shell and directory until fresh markers arrive', async () => {
  const paths: string[] = []
  const writes: string[] = []
  const errors: string[] = []
  let emit!: (event: unknown) => void
  const client = {
    subscribe(_id: string, _runtime: string, next: typeof emit) {
      emit = next
      return () => {}
    },
    async request({ operation, data }: { data?: string; operation?: { type: string; cwd: string } }) {
      if (data) writes.push(atob(data))
      if (!operation) return { type: 'ack' }
      paths.push(operation.cwd)
      return {
        type: 'workspace',
        result:
          operation.type === 'inspectBranchMetadata'
            ? { type: 'branchMetadata', snapshot: { repository: operation.cwd } }
            : { type: 'repoWorktrees', entries: [{ isMain: true, path: '/main' }] },
      }
    },
    async notify({ data }: { data: string }) {
      writes.push(atob(data))
    },
  } as unknown as WakuClient
  const bridge = new TerminalBridge(
    client,
    'same-pty',
    'task',
    '/launch',
    {
      write: async () => {},
      title() {},
      exit() {},
      error: (message) => errors.push(message),
    },
    true,
    undefined,
    { workingDirectory: '/active', running: true, lastExit: null },
  )
  try {
    bridge.receive({ type: 'ready', cols: 80, rows: 24 })
    await Bun.sleep(0)
    bridge.navigate('primary', async () => 'plain')
    await Bun.sleep(0)
    expect(writes).toEqual([])
    expect(errors[0]).toContain('idle shell')
    expect(paths).toEqual(['/active', '/active'])
    emit({
      event: {
        kind: 'terminalOutput',
        payload: {
          data: btoa('\x1b]0;goddard-shell:end:0\x07\x1b]0;goddard-shell:cwd:/updated\x07'),
        },
      },
    })
    bridge.navigate('primary', async () => 'plain')
    await Bun.sleep(0)
    expect(paths.slice(2)).toEqual(['/updated', '/updated'])
    expect(writes).toEqual(['\x03', "cd -- '/main'", '\r'])
  } finally {
    await bridge.close()
  }
})

test('terminal action history ignores restored prompts and counts custom commands only on launch', async () => {
  for (const mode of ['fresh', 'restored', 'custom', 'sync', 'restored-custom']) {
    let output!: (event: unknown) => void
    const runs: string[] = []
    const emit = (markers: string[]) => {
      const data = btoa(markers.map((marker) => '\x1b]2;goddard-' + marker + '\x07').join(''))
      output({ event: { kind: 'terminalOutput', payload: { data } } })
    }
    const client = {
      subscribe: (_id: string, _runtime: string, listener: typeof output) => {
        output = listener
        return () => {}
      },
      request: async (command: { type: string }) => {
        if (command.type === 'resizeTerminal') emit(['shell:begin', 'shell:end:0'])
        return { type: 'ack' }
      },
    } as unknown as WakuClient
    const custom = mode === 'custom' || mode === 'sync'
    const bridge = new TerminalBridge(
      client,
      'terminal',
      'task',
      '/work',
      {
        write: async () => {},
        title() {},
        commandRun: (action) => runs.push(action),
        exit() {},
        error() {},
      },
      mode.startsWith('restored'),
      custom
        ? { id: 'custom', script: 'true', icon: 'terminal', close_on_success: false }
        : undefined,
      undefined,
      mode === 'sync' ? 'sync-base' : mode === 'restored-custom' ? 'terminal-command' : undefined,
    )
    bridge.receive({ type: 'ready', cols: 80, rows: 24 })
    await new Promise((resolve) => setTimeout(resolve, 0))
    emit(['shell:end:0'])
    const action = mode === 'sync' ? 'sync-base' : 'terminal-command'
    expect(runs).toEqual(custom ? [action] : [])
    emit(['shell:begin', 'shell:end:1'])
    if (custom) emit(['command-exit:1'])
    expect(runs).toEqual(mode === 'restored-custom' ? [] : [action])
    await bridge.close()
  }
})

for (const scenario of ['success', 'failure', 'no status', 'rejected', 'disconnect'] as const) {
  test(`background command reports one final status after ${scenario}`, async () => {
    let emit!: (event: unknown) => void
    let connection!: (state: 'connected' | 'disconnected') => void
    const results: Array<number | null> = []
    const finalScreens: string[] = []
    let screen = ''
    const client = {
      subscribe: (_id: string, _runtime: string, listener: typeof emit) => {
        emit = listener
        return () => {}
      },
      subscribeConnectionState: (listener: typeof connection) => {
        connection = listener
        return () => {}
      },
      request: async ({ type }: { type: string }) => {
        if (type === 'openCommandTerminal') {
          if (scenario === 'rejected') throw Error('startup failed')
          if (scenario === 'disconnect') {
            connection('disconnected')
            throw Error('lost acknowledgement')
          }
        }
        return { type: 'ack' }
      },
    } as unknown as WakuClient
    const bridge = new TerminalBridge(
      client,
      'id',
      'task',
      '/work',
      {
        write: async data => {
          await Promise.resolve()
          screen += atob(data)
        },
        commandTail: final => {
          if (final) finalScreens.push(screen)
        },
        title() {},
        exit() {},
        error() {},
        commandFinished: (code) => { results.push(code) },
      },
      false,
      { id: 'test', icon: 'terminal', script: 'true', close_on_success: true },
    )
    const tick = () => new Promise((resolve) => setTimeout(resolve, 0))
    bridge.receive({ type: 'ready', cols: 80, rows: 24 })
    await tick()
    if (scenario === 'disconnect') {
      expect(results).toEqual([])
      connection('connected')
      await tick()
    }
    if (scenario !== 'rejected') {
      if (scenario !== 'no status') {
        const code = scenario === 'failure' ? 7 : 0
        const data = btoa(`output\x1b]2;goddard-command-exit:${code}\x07`)
        emit({ event: { kind: 'terminalOutput', payload: { data } } })
        emit({ event: { kind: 'terminalOutput', payload: { data } } })
      }
      emit({ event: { kind: 'terminalExited' } })
    }
    await tick()
    expect(results).toEqual([
      scenario === 'failure' ? 7 : scenario === 'no status' || scenario === 'rejected' ? null : 0,
    ])
    if (scenario === 'failure') expect(finalScreens).toEqual(['output\x1b]2;goddard-command-exit:7\x07'])
    else if (scenario === 'success' || scenario === 'disconnect') expect(finalScreens).toEqual([])
    await bridge.close()
  })
}

test('paste and reviewed commands reject output that overtakes the mode read or insertion', async () => {
  let output!: (event: unknown) => void
  const writes: string[] = []
  const client = {
    subscribe: (_id: string, _runtime: string, listener: typeof output) => {
      output = listener
      return () => {}
    },
    request: async ({ data }: { data?: string }) => {
      if (data) writes.push(atob(data))
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const bridge = new TerminalBridge(client, 'terminal', undefined, '/work', {
    write: async () => {},
    title() {},
    exit() {},
    error() {},
  })
  bridge.receive({ type: 'ready', cols: 80, rows: 24 })
  await Bun.sleep(0)
  const target = bridge.commandTarget(bridge.inputEpoch)!
  const emit = (data: string) =>
    output({ event: { kind: 'terminalOutput', payload: { data: btoa(data) } } })
  await expect(target.mode(async () => {
    emit('\x1b[?2004l')
    return true
  })).rejects.toThrow('output changed')
  expect(() => target.insert('stale paste')).toThrow('output changed')
  expect(await target.mode(async () => 'plain')).toBe('plain')
  emit('\x1b[?1049h')
  expect(() => target.insert('stale command')).toThrow('output changed')
  emit('\x1b[?1049l')
  expect(await target.mode(async () => 'plain')).toBe('plain')
  await target.insert('fresh')
  await Bun.sleep(0)
  expect(writes).toEqual(['fresh'])
  await bridge.close()
})

test('checkout rechecks prompt output before interrupt and before pasting the directory', async () => {
  for (const change of ['during read', 'alternate', 'bracketed', 'plain']) {
    let output!: (event: unknown) => void
    const writes: string[] = []
    const errors: string[] = []
    const emit = (text: string) =>
      output({ event: { kind: 'terminalOutput', payload: { data: btoa(text) } } })
    const client = {
      subscribe: (_id: string, _runtime: string, listener: typeof output) => {
        output = listener
        return () => {}
      },
      async request({ operation, data }: { data?: string; operation?: { type: string } }) {
        if (data) {
          const text = atob(data)
          writes.push(text)
          if (text === '\x03' && change !== 'plain')
            emit(change === 'alternate' ? '\x1b[?1049h' : '\x1b[?2004h')
        }
        if (!operation) return { type: 'ack' }
        return {
          type: 'workspace',
          result: operation.type === 'inspectBranchMetadata'
            ? { type: 'branchMetadata', snapshot: { repository: '/work' } }
            : { type: 'repoWorktrees', entries: [{ isMain: true, path: '/main' }] },
        }
      },
    } as unknown as WakuClient
    const bridge = new TerminalBridge(client, 'terminal', 'task', '/work', {
      write: async () => {},
      title() {},
      exit() {},
      error: message => errors.push(message),
    })
    bridge.receive({ type: 'ready', cols: 80, rows: 24 })
    await Bun.sleep(0)
    const oldPrompt = bridge.commandTarget(bridge.inputEpoch)!
    let reads = 0
    bridge.navigate('primary', async () => {
      if (change === 'during read') emit('\x1b[?1049h')
      return ++reads === 1 ? 'plain' : change
    })
    await Bun.sleep(0)
    if (change === 'during read') {
      expect(writes).toEqual([])
      expect(errors[0]).toContain('output changed')
    } else {
      expect(oldPrompt.current()).toBeFalse()
      if (change === 'alternate') {
        expect(writes).toEqual(['\x03'])
        expect(errors[0]).toContain('full-screen')
      } else {
        const command = "cd -- '/main'"
        expect(writes).toEqual([
          '\x03', change === 'plain' ? command : '\x1b[200~' + command + '\x1b[201~', '\r',
        ])
        expect(errors).toEqual([])
      }
    }
    expect(reads).toBe(change === 'plain' || change === 'during read' ? 1 : 2)
    await bridge.close()
  }
})

test('terminal context includes queued writes at Enter, excludes later writes and recovers from a failed read', async () => {
  let output!: (event: unknown) => void
  const client = {
    subscribe: (_id: string, _runtime: string, listener: typeof output) => {
      output = listener
      return () => {}
    },
    request: async () => ({ type: 'ack' }),
    notify: async () => {},
  } as unknown as WakuClient
  let screen = ''
  const bridge = new TerminalBridge(client, 'terminal', undefined, '/work', {
    write: async (data) => { screen += atob(data) },
    title() {},
    exit() {},
    error() {},
  })
  bridge.receive({ type: 'ready', cols: 80, rows: 24 })
  await Bun.sleep(0)
  const target = bridge.commandTarget(bridge.inputEpoch)!
  const emit = (data: string) =>
    output({ event: { kind: 'terminalOutput', payload: { data: btoa(data) } } })
  emit('before')
  const first = target.context(async () => {
    await Bun.sleep(0)
    return screen
  })
  emit(' after')
  expect(await first).toBe('before')
  expect(await target.context(async () => screen)).toBe('before after')
  await expect(target.context(async () => { throw new Error('read failed') })).rejects.toThrow('read failed')
  emit(' recovered')
  expect(await target.context(async () => screen)).toBe('before after recovered')
  await expect(target.context(async () => {
    bridge.receive({ type: 'input', data: 'changed' })
    return screen
  })).rejects.toThrow('input changed')
  await bridge.close()
})

async function reconnectScreen(
  pasteMode?: (screen: string) => Promise<unknown>,
  beforeWrite?: () => Promise<void>,
  beforeNotify?: () => Promise<void>,
) {
  const resizes: number[] = []
  const pasted: string[] = []
  let connection!: (state: 'connected' | 'disconnected') => void
  let output!: (event: unknown) => void
  const claims: Array<(value: unknown) => void> = []
  const writes: string[] = []
  const errors: string[] = []
  let screen = ''
  const lookups: string[] = []
  let releaseReset!: () => void
  const reset = new Promise<void>((resolve) => {
    releaseReset = resolve
  })
  const client = {
    subscribe: (_id: string, _runtime: string, listener: typeof output) => {
      output = listener
      return () => {}
    },
    subscribeConnectionState(listener: typeof connection) {
      connection = listener
      listener('connected')
      return () => {}
    },
    async request({
      type,
      data,
      operation,
    }: {
      type: string
      data?: string
      operation?: { type: string; cwd: string }
    }) {
      if (type === 'writeTerminal' && data) {
        await beforeWrite?.()
        writes.push(Buffer.from(data, 'base64').toString('utf8'))
      }
      if (type === 'resizeTerminal') return new Promise((resolve) => claims.push(resolve))
      if (operation) lookups.push(operation.cwd)
      if (operation?.type === 'inspectBranchMetadata')
        return {
          type: 'workspace',
          result: { type: 'branchMetadata', snapshot: { repository: '/work' } },
        }
      if (operation?.type === 'listWorktrees')
        return {
          type: 'workspace',
          result: { type: 'repoWorktrees', entries: [{ isMain: true, path: '/main' }] },
        }
      return { type: 'ack' }
    },
    notify: async ({ data, cols }: { data?: string; cols?: number }) => {
      if (cols) resizes.push(cols)
      if (data && beforeNotify) await beforeNotify()
      if (data) writes.push(Buffer.from(data, 'base64').toString('utf8'))
    },
  } as unknown as WakuClient
  const bridge = new TerminalBridge(client, 'terminal', 'task', '/work', {
    pasteMode: pasteMode && (() => pasteMode(screen)),
    pasted: () => pasted.push(screen),
    write: async (data) => {
      screen += atob(data)
    },
    reset: async () => {
      await reset
      screen = ''
    },
    title() {},
    exit() {},
    error: (message) => errors.push(message),
  })
  const emit = (text: string) =>
    output({ event: { kind: 'terminalOutput', payload: { data: btoa(text) } } })
  const reconnect = () => {
    connection('disconnected')
    connection('connected')
  }
  bridge.receive({ type: 'ready', cols: 80, rows: 24 })
  await Bun.sleep(0)
  emit('old')
  await Bun.sleep(0)
  reconnect()
  return {
    bridge,
    writes,
    resizes,
    pasted,
    errors,
    reconnect,
    emit,
    releaseReset,
    lookups,
    claim: (type = 'ack') => claims.shift()!({ type }),
    screen: () => screen,
  }
}

test('context and paste mode wait for the reconnect claim, renderer reset and replayed output', async () => {
  const f = await reconnectScreen()
  const target = f.bridge.commandTarget(f.bridge.inputEpoch)!
  const reads: string[] = []
  const read = async () => {
    reads.push(f.screen())
    return f.screen()
  }
  const context = target.context(read)
  const mode = target.mode(read)
  f.emit('replayed')
  await Bun.sleep(0)
  expect(reads).toEqual([])
  f.claim()
  await Bun.sleep(0)
  expect(reads).toEqual([])
  f.emit(':live')
  f.releaseReset()
  expect(await context).toBe('replayed:live')
  expect(await mode).toBe('replayed:live')
  expect(f.writes).toEqual([])
  await f.bridge.close()
})

test('checkout cannot interrupt a full-screen program restored during reconnect', async () => {
  const f = await reconnectScreen()
  const reads: string[] = []
  f.bridge.navigate('primary', async () => {
    reads.push(f.screen())
    return f.screen() === 'alternate' ? 'alternate' : 'plain'
  })
  await Bun.sleep(0)
  expect(reads).toEqual([])
  f.emit('alternate')
  f.claim()
  f.releaseReset()
  await Bun.sleep(0)
  expect(reads).toEqual(['alternate'])
  expect(f.errors[0]).toContain('full-screen')
  expect(f.writes).toEqual([])
  await f.bridge.close()
})

test('checkout lookup waits for the shell directory reported in the replay', async () => {
  const f = await reconnectScreen()
  f.bridge.navigate('primary', async () => 'plain')
  await Bun.sleep(0)
  expect(f.lookups).toEqual([])
  f.emit('\x1b]0;goddard-shell:cwd:/moved\x07')
  f.claim()
  f.releaseReset()
  await Bun.sleep(0)
  expect(f.lookups).toEqual(['/moved', '/moved'])
  expect(f.writes).toEqual(['\x03', "cd -- '/main'", '\r'])
  expect(f.errors).toEqual([])
  await f.bridge.close()
})

test('interrupted and failed claims never read stale command context or authorize a paste', async () => {
  const f = await reconnectScreen()
  const reads: string[] = []
  const read = async () => {
    reads.push(f.screen())
    return 'plain'
  }
  const old = f.bridge.commandTarget(f.bridge.inputEpoch)!
  const context = old.context(read)
  f.reconnect()
  f.claim()
  await expect(context).rejects.toThrow('input changed')
  const next = f.bridge.commandTarget(f.bridge.inputEpoch)!
  const mode = next.mode(read)
  f.claim('unexpected')
  await expect(mode).rejects.toThrow('reconnect')
  expect(() => next.insert('stale')).toThrow('output changed')
  expect(reads).toEqual([])
  expect(f.writes).toEqual([])
  await f.bridge.close()
})

test('keyboard paste waits for the restored mode and stays ahead of later keys', async () => {
  const reads: string[] = []
  const f = await reconnectScreen(async screen => {
    reads.push(screen)
    return screen === 'bracketed'
  })
  const previous = f.bridge.commandTarget(f.bridge.inputEpoch)!
  f.bridge.receive({ type: 'paste', data: 'α\nβ\x1b[201~' })
  f.bridge.receive({ type: 'input', data: 'later' })
  expect(previous.current()).toBe(false)
  f.emit('bracketed')
  f.claim()
  await Bun.sleep(0)
  expect(reads).toEqual([])
  expect(f.writes).toEqual([])
  f.releaseReset()
  await Bun.sleep(0)
  expect(reads).toEqual(['bracketed'])
  expect(f.writes).toEqual(['\x1b[200~α\nβ[201~\x1b[201~', 'later'])
  expect(f.pasted).toEqual(['bracketed'])
  f.emit('plain')
  f.bridge.receive({ type: 'paste', data: 'plain\ntext' })
  await Bun.sleep(0)
  expect(f.writes.at(-1)).toBe('plain\ntext')
  expect(f.errors).toEqual([])
  await f.bridge.close()
})

test('a second reconnect cannot inherit keyboard paste while the renderer is sampling mode', async () => {
  let finish!: (mode: boolean) => void
  const f = await reconnectScreen(() => new Promise(resolve => { finish = resolve }))
  const epoch = f.bridge.inputEpoch
  f.claim()
  f.releaseReset()
  f.bridge.receive({ type: 'paste', data: 'old connection' }, epoch)
  await Bun.sleep(0)
  f.reconnect()
  finish(true)
  f.claim()
  f.bridge.receive({ type: 'paste', data: 'late callback' }, epoch)
  f.bridge.receive({ type: 'input', data: 'fresh' })
  await Bun.sleep(0)
  expect(f.pasted).toEqual([])
  expect(f.writes).toEqual(['fresh'])
  expect(f.errors).toEqual([])
  await f.bridge.close()
})

test('keyboard paste cannot write using a mode overtaken by new output', async () => {
  const f = await reconnectScreen(async () => {
    f.emit('mode change')
    return true
  })
  f.claim()
  f.releaseReset()
  const epoch = f.bridge.inputEpoch
  f.bridge.receive({ type: 'paste', data: 'stale' })
  f.bridge.receive({ type: 'input', data: '\r' })
  await Bun.sleep(0)
  f.bridge.receive({ type: 'input', data: 'late callback' }, epoch)
  await Bun.sleep(0)
  expect(f.errors[0]).toContain('output changed')
  expect(f.pasted).toEqual([])
  expect(f.writes).toEqual([])
  await f.bridge.close()
})

test('missing paste mode drops queued input but preserves resizes and a fresh retry', async () => {
  let reads = 0
  const f = await reconnectScreen(async () => (++reads === 1 ? null : false))
  f.claim()
  f.releaseReset()
  f.bridge.receive({ type: 'paste', data: 'first' })
  f.bridge.receive({ type: 'paste', data: 'second' })
  f.bridge.receive({ type: 'resize', cols: 90, rows: 24 })
  f.bridge.receive({ type: 'input', data: 'suffix\r' })
  await Bun.sleep(0)
  expect(f.writes).toEqual([])
  expect(f.pasted).toEqual([])
  expect(f.errors).toHaveLength(1)
  expect(f.resizes).toEqual([90])
  f.bridge.receive({ type: 'paste', data: 'retry' })
  f.bridge.receive({ type: 'input', data: '\r' })
  await Bun.sleep(0)
  expect(f.writes).toEqual(['retry', '\r'])
  expect(reads).toBe(2)
  await f.bridge.close()
})

test('reviewed insertion releases Enter and confirms selection only after the daemon accepts it', async () => {
  const ack = Promise.withResolvers<void>()
  const f = await reconnectScreen(undefined, () => ack.promise)
  f.claim()
  f.releaseReset()
  const target = f.bridge.commandTarget(f.bridge.inputEpoch)!
  await target.mode(async () => 'plain')
  let inserted = false
  const pending = target.insert('pwd').then(confirmed => { inserted = confirmed })
  f.bridge.receive({ type: 'input', data: '\r' })
  await Bun.sleep(0)
  expect(f.writes).toEqual([])
  expect(inserted).toBe(false)
  ack.resolve()
  await pending
  await Bun.sleep(0)
  expect(f.writes).toEqual(['pwd', '\r'])
  expect(inserted).toBe(true)
  await f.bridge.close()
})

test('a prompt change behind a pending acknowledgement cancels a reviewed insertion and Enter', async () => {
  const ack = Promise.withResolvers<void>()
  const f = await reconnectScreen(async () => false, () => ack.promise)
  f.claim()
  f.releaseReset()
  f.bridge.receive({ type: 'paste', data: 'first' })
  await Bun.sleep(0)
  const target = f.bridge.commandTarget(f.bridge.inputEpoch)!
  await target.mode(async () => 'plain')
  const pending = target.insert('second')
  f.bridge.receive({ type: 'input', data: '\r' })
  f.emit('changed prompt')
  ack.resolve()
  await expect(pending).rejects.toThrow('Terminal output changed')
  await Bun.sleep(0)
  expect(f.writes).toEqual(['first'])
  expect(f.errors).toEqual([])
  await f.bridge.close()
})

test('a rejected checkout command suppresses automatic and queued Enter without losing resize', async () => {
  const ack = Promise.withResolvers<void>()
  let writes = 0
  const f = await reconnectScreen(undefined, async () => {
    if (++writes === 2) await ack.promise
  })
  f.claim()
  f.releaseReset()
  f.bridge.navigate('primary', async () => 'plain')
  await Bun.sleep(0)
  expect(f.writes).toEqual(['\x03'])
  f.bridge.receive({ type: 'input', data: '\r' })
  f.bridge.receive({ type: 'resize', cols: 100, rows: 28 })
  ack.reject(new Error('queue full'))
  await Bun.sleep(0)
  expect(f.errors).toEqual(['Could not switch terminal checkout: queue full'])
  expect(f.writes).toEqual(['\x03'])
  expect(f.resizes).toEqual([100])
  f.bridge.receive({ type: 'input', data: 'fresh' })
  await Bun.sleep(0)
  expect(f.writes).toEqual(['\x03', 'fresh'])
  await f.bridge.close()
})

for (const reconnect of [false, true]) {
  test(`rejected paste write drops Enter and allows fresh input ${reconnect ? 'after reconnect' : 'on the same PTY'}`, async () => {
    let rejectWrite!: (reason: Error) => void
    let first = true
    const f = await reconnectScreen(
      async () => false,
      async () => {
        if (!first) return
        first = false
        return new Promise<void>((_, reject) => {
          rejectWrite = reject
        })
      },
    )
    f.claim()
    f.releaseReset()
    f.bridge.receive({ type: 'paste', data: 'missing' })
    f.bridge.receive({ type: 'input', data: '\r' })
    await Bun.sleep(0)
    const target = f.bridge.commandTarget(f.bridge.inputEpoch)!
    if (reconnect) {
      f.reconnect()
      f.claim()
      f.bridge.receive({ type: 'input', data: 'fresh' })
    }
    rejectWrite(new Error('write failed'))
    await Bun.sleep(0)
    expect(target.current()).toBe(false)
    expect(f.errors).toEqual(reconnect ? [] : ['write failed'])
    expect(f.pasted).toEqual([])
    if (!reconnect) f.bridge.receive({ type: 'input', data: 'fresh' })
    await Bun.sleep(0)
    expect(f.writes).toEqual(['fresh'])
    await f.bridge.close()
  })
}

for (const reconnect of [false, true]) {
  test(`failed typing drops queued Enter and preserves fresh input ${reconnect ? 'after reconnect' : 'on the same PTY'}`, async () => {
    let rejectWrite!: (cause: Error) => void
    let first = true
    const f = await reconnectScreen(async () => false, undefined, async () => {
      if (!first) return
      first = false
      return new Promise<void>((_, reject) => { rejectWrite = reject })
    })
    f.claim()
    f.releaseReset()
    f.bridge.receive({ type: 'input', data: 'partial' })
    f.bridge.receive({ type: 'input', data: ' suffix' })
    f.bridge.receive({ type: 'input', data: '\r' })
    f.bridge.receive({ type: 'paste', data: 'queued' })
    f.bridge.receive({ type: 'resize', cols: 111, rows: 30 })
    await Bun.sleep(0)
    const old = f.bridge.inputEpoch
    if (reconnect) {
      f.reconnect()
      f.claim()
      f.bridge.receive({ type: 'input', data: 'fresh' })
    }
    rejectWrite(new Error('send failed'))
    await Bun.sleep(0)
    expect(f.bridge.inputEpoch).not.toBe(old)
    f.bridge.receive({ type: 'input', data: '\r' }, old)
    if (!reconnect) f.bridge.receive({ type: 'input', data: 'fresh' })
    await Bun.sleep(0)
    expect(f.errors).toEqual(reconnect ? [] : ['send failed'])
    expect(f.writes).toEqual(['fresh'])
    expect(f.resizes).toEqual([111])
    expect(f.pasted).toEqual([])
    await f.bridge.close()
  })
}

test('old WebKit gestures cannot act on a reconnected terminal while focus and size stay current', async () => {
  let connection!: (state: 'connected' | 'disconnected') => void
  const calls: string[] = []
  const client = {
    connected: true,
    subscribe: () => () => {},
    subscribeConnectionState(listener: typeof connection) {
      connection = listener
      return () => {}
    },
    async request() { return { type: 'ack' } },
    async notify({ type }: { type: string }) { calls.push(type) },
  } as unknown as WakuClient
  const bridge = new TerminalBridge(client, 'terminal', 'task', '/work', {
    write: async () => {},
    title() {},
    exit() {},
    error: message => calls.push(message),
    shortcut: key => calls.push(key),
    openServer: tab => calls.push(tab ? 'tab' : 'browser'),
    escape: action => calls.push(action),
    focus: focused => calls.push(String(focused)),
  })
  bridge.receive({ type: 'ready', cols: 80, rows: 24 })
  await Bun.sleep(0)
  const before = bridge.inputEpoch
  connection('disconnected')
  const offline = bridge.inputEpoch
  connection('connected')
  for (const token of [before, offline]) {
    for (const shortcut of ['stop-task', 'branch-release', 'workspace-confirm', 'run-script', 'archive', 'close'])
      bridge.receive({ type: 'shortcut', shortcut }, token)
    bridge.receive({ type: 'escape', action: 'arm', deadline: 1000 }, token)
    bridge.receive({ type: 'escape', action: 'hide' }, token)
    bridge.receive({ type: 'openServer', inTab: true }, token)
  }
  bridge.receive({ type: 'focus', focused: false }, before)
  bridge.receive({ type: 'resize', cols: 120, rows: 35 }, offline)
  bridge.receive({ type: 'openServer', inTab: true })
  bridge.receive({ type: 'shortcut', shortcut: 'branch-open' })
  bridge.receive({ type: 'escape', action: 'arm', deadline: 2000 })
  await Bun.sleep(0)
  expect(calls).toEqual(['false', 'tab', 'branch-open', 'arm', 'resizeTerminal'])
  await bridge.close()
})

test('an obsolete startup rejection cannot cover a newer PTY claim result', async () => {
  for (const outcome of ['success', 'failed', 'same socket']) {
    const start = Promise.withResolvers<{ type: 'ack' }>()
    let connection!: (state: 'connected' | 'disconnected') => void
    const calls: string[] = []
    const errors: string[] = []
    const client = {
      connected: true,
      subscribe: () => () => {},
      subscribeConnectionState(listener: typeof connection) {
        connection = listener
        return () => {}
      },
      async request({ type }: { type: string }) {
        calls.push(type)
        if (type === 'openTerminal') return start.promise
        if (type === 'resizeTerminal' && outcome === 'failed') throw new Error('current claim failed')
        return { type: 'ack' }
      },
      async notify({ type }: { type: string }) { calls.push(type) },
    } as unknown as WakuClient
    const bridge = new TerminalBridge(client, 'terminal', 'task', '/work', {
      write: async () => {},
      title() {},
      exit() {},
      error: message => errors.push(message),
    })
    bridge.receive({ type: 'ready', cols: 80, rows: 24 })
    await Bun.sleep(0)
    if (outcome !== 'same socket') {
      connection('disconnected')
      connection('connected')
      await Bun.sleep(0)
    }
    start.reject(new Error('startup lost'))
    if (outcome === 'success') bridge.receive({ type: 'input', data: 'a' })
    await Bun.sleep(0)
    expect(errors).toEqual(outcome === 'success' ? [] :
      [outcome === 'failed' ? 'current claim failed' : 'startup lost'])
    expect(calls).toEqual(outcome === 'same socket' ? ['openTerminal', 'closeTerminal'] :
      ['openTerminal', 'resizeTerminal', ...(outcome === 'success' ? ['writeTerminal'] : [])])
    await bridge.close()
  }
})

test('an SSH renderer replacement continues a drained command marker without rerunning the script', async () => {
  const marker = '\x1b]2;goddard-command-exit:17\x1b\\'
  for (const boundary of [1, 2, 11, marker.length - 2, marker.length - 1, marker.length, marker.length + 1]) {
    const staleOwner = boundary > marker.length
    const calls: string[] = []
    const results: Array<number | null> = []
    const claim = { prefix: new Uint8Array() }
    const command = { id: 'test', icon: 'terminal', script: 'false', close_on_success: false } as const
    const first = Promise.withResolvers<{ type: 'ack' }>()
    function attach(tail: string, delayed: boolean) {
      let emit!: (event: unknown) => void
      const client = {
        connected: true,
        subscribe: (_id: string, _runtime: string, listener: typeof emit) => {
          emit = listener
          return () => {}
        },
        async request({ type }: { type: string }) {
          calls.push(type)
          if (type === 'resizeTerminal') {
            if (tail) emit({ event: { kind: 'terminalOutput', payload: { data: btoa(tail) } } })
            if (delayed) return first.promise
            if (!staleOwner) emit({ event: { kind: 'terminalExited' } })
          }
          return { type: 'ack' }
        },
      } as unknown as WakuClient
      const bridge = new TerminalBridge(client, 'pane', 'task', '/work', {
        commandClaim: claim,
        write: async () => {},
        title() {},
        exit() {},
        error: message => calls.push(message),
        commandFinished: code => {
          if (delayed && staleOwner) return false
          results.push(code)
        },
      }, true, command)
      bridge.receive({ type: 'ready', cols: 80, rows: 24 })
      return bridge
    }
    const prior = attach('output' + marker.slice(0, boundary), true)
    await Bun.sleep(0)
    prior.detach()
    const next = attach(marker.slice(boundary), false)
    first.resolve({ type: 'ack' })
    await Bun.sleep(0)
    expect(results).toEqual([17])
    expect(calls).toEqual(['resizeTerminal', 'resizeTerminal'])
    await next.close()
  }
})

test('only an uninterrupted new shell without queued input can follow the task checkout', async () => {
  for (const mode of ['idle', 'input', 'paste', 'resume', 'disconnect']) {
    let connection!: (state: string) => void
    const client = {
      connected: true,
      subscribe: () => () => {},
      subscribeConnectionState(listener: typeof connection) {
        connection = listener
        return () => {}
      },
      request: async () => ({ type: 'ack' }),
      notify: async () => {},
    } as unknown as WakuClient
    const bridge = new TerminalBridge(client, 'terminal', 'task', '/repo', {
      write: async () => {}, title() {}, exit() {}, error() {},
    }, mode === 'resume')
    expect(bridge.canFollowWorkspace).toBe(false)
    bridge.receive({ type: 'ready', cols: 80, rows: 24 })
    await Bun.sleep(0)
    if (mode === 'input' || mode === 'paste') bridge.receive({ type: mode, data: 'unfinished' })
    if (mode === 'disconnect') {
      connection('disconnected')
      connection('connected')
    }
    expect(bridge.canFollowWorkspace).toBe(mode === 'idle')
    await bridge.close()
    expect(bridge.canFollowWorkspace).toBe(false)
  }
})

test('a workspace move cannot retire a shell until the daemon confirms its startup', async () => {
  const opening = Promise.withResolvers<{ type: 'ack' }>()
  const client = {
    connected: true,
    subscribe: () => () => {},
    request: async (command: { type: string }) =>
      command.type === 'openTerminal' ? opening.promise : { type: 'ack' },
  } as unknown as WakuClient
  const bridge = new TerminalBridge(client, 'terminal', 'task', '/repo', {
    write: async () => {}, title() {}, exit() {}, error() {},
  })
  bridge.receive({ type: 'ready', cols: 80, rows: 24 })
  await Bun.sleep(0)
  expect(bridge.canFollowWorkspace).toBe(false)
  opening.resolve({ type: 'ack' })
  await Bun.sleep(0)
  expect(bridge.canFollowWorkspace).toBe(true)
  await bridge.close()
})
