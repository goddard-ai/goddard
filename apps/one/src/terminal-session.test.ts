import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { TerminalSession } from './terminal-session'

test('standalone terminals open without claiming a task owner', async () => {
  let command: unknown
  const client = {
    subscribe: () => () => {},
    request: async (value: unknown) => {
      command = value
      return {}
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
      return {}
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

test('closing during terminal startup closes the PTY once it opens', async () => {
  let resolve!: (value: unknown) => void
  const requests: string[] = []
  const client = {
    subscribe: () => () => requests.push('unsubscribe'),
    request: () =>
      new Promise((done) => {
        resolve = done
      }),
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

test('a failed open response still attempts to close a possibly opened PTY', async () => {
  const requests: string[] = []
  const client = {
    subscribe: () => () => {},
    request: async () => {
      throw new Error('connection lost')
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
  await expect(terminal.close()).rejects.toThrow('connection lost')
  expect(requests).toEqual(['closeTerminal'])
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
