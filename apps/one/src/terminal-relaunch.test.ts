import { invalidateCheckout } from './workspace-invalidation'
import { ensurePromptWorkspace } from './workspace-restoration'
import { expect, test } from 'bun:test'
import { WakuRpcError, type AgentSession, type WakuClient } from '@waku/client'
import {
  missingShellHandler,
  restoredDirectory,
  relaunchTerminal,
  replacePaneId,
} from './terminal-relaunch'
import { TerminalSession } from './terminal-session'
import type { DesktopTerminal } from './terminal-layout'
const saved: DesktopTerminal = {
  id: 'old',
  owner: 'task',
  cwd: '/work',
  title: 'Terminal',
  customTitle: 'Build',
  pinned: true,
  error: null,
  exited: false,
  resume: true,
  shell: { workingDirectory: '/work/sub', running: true, lastExit: 1 },
}
const task = { id: 'task', workspace: { kind: 'worktree', path: '/work' } } as AgentSession

test('cold restoration uses a fresh identity, last directory and the same pane position', () => {
  const replacement = relaunchTerminal(saved, [task], [])!
  expect(replacement.id).not.toBe(saved.id)
  expect(replacement).toMatchObject({
    owner: 'task',
    cwd: '/work',
    customTitle: 'Build',
    pinned: true,
    resume: false,
    launchDirectory: '/work/sub',
    shell: { workingDirectory: '/work/sub', running: false, lastExit: null },
  })
  const tree = { first: 'a', second: { first: 'old', second: 'b', down: true }, down: false }
  expect(replacePaneId(tree, 'old', replacement.id)).toEqual({
    ...tree,
    second: { ...tree.second, first: replacement.id },
  })
  expect(relaunchTerminal(replacement, [task], [])).toBeNull()
})
test('missing, changed, private, archived and detached workspaces do not start new shells', () => {
  expect(relaunchTerminal(saved, [], [])).toBeNull()
  for (const change of [
    { incognito: true },
    { archived_at: 5 },
    { workspace: { kind: 'worktree', path: '/elsewhere' } },
    { workspace: { kind: 'worktree', path: '/work', adoptedBy: 'next' } },
  ])
    expect(relaunchTerminal(saved, [{ ...task, ...change } as AgentSession], [])).toBeNull()
  expect(relaunchTerminal({ ...saved, detached: 'workspace-changed' }, [task], [])).toBeNull()
})
test('only an exact missing-PTY response on initial attach triggers recovery and queued input is discarded', async () => {
  for (const error of [
    new WakuRpcError('daemon terminal old is not running'),
    new WakuRpcError('daemon terminal other is not running'),
    new Error('timeout'),
  ]) {
    const calls: string[] = []
    const client = {
      connected: true,
      subscribe: () => () => {},
      request: async ({ type }: { type: string }) => {
        calls.push(type)
        throw error
      },
      notify: async () => calls.push('input'),
    } as unknown as WakuClient
    const session = new TerminalSession(
      client,
      'old',
      'task',
      '/work',
      {
        output() {},
        error() {},
        exit() {
          calls.push('exit')
        },
        missingOnRestore() {
          calls.push('missing')
        },
      },
      true,
    )
    const opening = session.open(80, 24)
    if (error.message === 'daemon terminal old is not running') {
      await Promise.all([opening, session.write(new Uint8Array([97]))])
      expect(calls).toEqual(['resizeTerminal', 'missing'])
    } else {
      await expect(opening).rejects.toThrow(error.message)
      expect(calls).toEqual(['resizeTerminal'])
    }
  }
})

test('a lost initial restore stays eligible only until the PTY acknowledges or produces output', async () => {
  for (const mode of ['timeout', 'interrupted', 'output', 'attached', 'command']) {
    const calls: string[] = []
    let connection!: (state: 'connected' | 'disconnected') => void
    let receive!: (event: unknown) => void
    const client = {
      connected: true,
      subscribe: (_id: string, _runtime: string, listener: typeof receive) => {
        receive = listener
        return () => {}
      },
      subscribeConnectionState: (listener: typeof connection) => {
        connection = listener
        return () => {}
      },
      async request({ type }: { type: string }) {
        calls.push(type)
        if (calls.length === 1) {
          if (mode === 'attached') return { type: 'ack' }
          if (mode === 'interrupted') connection('disconnected')
          throw new Error('timeout')
        }
        throw new WakuRpcError('daemon terminal old is not running')
      },
      notify: async () => calls.push('input'),
    } as unknown as WakuClient
    const session = new TerminalSession(
      client,
      'old',
      'task',
      '/work',
      {
        output() {},
        error: () => calls.push('error'),
        exit: () => calls.push('exit'),
        missingOnRestore: () => calls.push('restore'),
      },
      true,
      mode === 'command' ? ({ name: 'Build' } as DesktopTerminal['command']) : undefined,
    )
    const opening = session.open(80, 24)
    if (mode === 'attached') await opening
    else await expect(opening).rejects.toThrow('timeout')
    if (mode === 'output')
      receive({ event: { kind: 'terminalOutput', payload: { data: btoa('prompt') } } })
    if (mode !== 'interrupted') connection('disconnected')
    connection('connected')
    await session.write(Uint8Array.of(13))
    connection('disconnected')
    connection('connected')
    expect(calls).toEqual([
      'resizeTerminal',
      'resizeTerminal',
      mode === 'timeout' || mode === 'interrupted' ? 'restore' : 'exit',
    ])
    session.detach()
  }
})

test('a deleted working directory falls back to the workspace but transport loss does not', async () => {
  const client = {
    connected: true,
    request: async ({ operation }: { operation: { path: string } }) => {
      if (operation.path === '/repo') return { type: 'workspace', result: { type: 'directory' } }
      throw new WakuRpcError('Directory not found')
    },
  } as unknown as WakuClient
  expect(await restoredDirectory(client, '/repo/gone', '/repo')).toBe('/repo')
  const lost = {
    connected: false,
    request: async () => {
      throw new Error('timeout')
    },
  } as unknown as WakuClient
  await expect(restoredDirectory(lost, '/repo/sub', '/repo')).rejects.toThrow('timeout')
})

test('only missing path errors for the saved directory permit a change of launch directory', async () => {
  const restore = (message: string, connected = true) =>
    restoredDirectory(
      {
        connected,
        request: async ({ operation }: { operation: { path: string } }) => {
          if (operation.path === '/repo')
            return { type: 'workspace', result: { type: 'directory' } }
          throw new WakuRpcError(message)
        },
      } as unknown as WakuClient,
      '/repo/sub',
      '/repo',
    )
  const prefix = 'could not open directory /repo/sub: '
  const missing = prefix + 'No such file or directory (os error 2)'
  expect(await restore(missing)).toBe('/repo')
  expect(await restore(prefix + 'Not a directory (os error 20)')).toBe('/repo')
  expect(await restore('not a directory: /repo/sub')).toBe('/repo')
  await expect(restore(missing, false)).rejects.toThrow(missing)
  for (const message of [
    prefix + 'Permission denied (os error 13)',
    'home directory is unavailable',
    missing.replace('/repo/sub', '/other'),
  ]) {
    await expect(restore(message)).rejects.toThrow(message)
  }
})

test('a missing command exits without probing its saved directory or starting a shell', async () => {
  for (const pane of [
    { commandTerminal: true },
    { command: { name: 'Build' } as NonNullable<DesktopTerminal['command']> },
  ]) {
    const calls: string[] = []
    const client = {
      subscribe: () => () => {},
      request: async ({ type }: { type: string }) => {
        calls.push(type)
        throw new WakuRpcError('daemon terminal old is not running')
      },
    } as unknown as WakuClient
    const session = new TerminalSession(
      client,
      'old',
      'task',
      '/repo',
      {
        output() {},
        exit: () => calls.push('exit'),
        error: () => calls.push('error'),
        missingOnRestore: missingShellHandler(client, pane, '/private/sub', '/repo', {
          current: () => true,
          restore: () => calls.push('restore'),
          error: () => calls.push('error'),
        }),
      },
      true,
      pane.command,
    )
    await session.open(80, 24)
    session.detach()
    expect(calls).toEqual(['resizeTerminal', 'exit'])
  }
})

test('only the original connection and pane can restore a missing shell', async () => {
  for (const [mode, expected] of [
    ['present', ['/repo/sub', 'stop']],
    ['deleted', ['/repo', 'stop']],
    ['reconnected', ['error', 'stop']],
    ['closed', ['stop']],
  ] as const) {
    const calls: string[] = []
    let current = true
    let connection!: (state: 'connected' | 'disconnected') => void
    const client = {
      connected: true,
      subscribeConnectionState(listener: typeof connection) {
        connection = listener
        listener('connected')
        return () => calls.push('stop')
      },
      async request({ operation }: { operation: { path: string } }) {
        if (operation.path === '/repo') return { type: 'workspace', result: { type: 'directory' } }
        if (mode === 'reconnected') {
          connection('disconnected')
          connection('connected')
        }
        if (mode === 'closed') current = false
        if (mode === 'deleted') throw new WakuRpcError('Directory not found')
        return { type: 'workspace', result: { type: 'directory' } }
      },
    } as unknown as WakuClient
    const missing = missingShellHandler(client, {}, '/repo/sub', '/repo', {
      current: () => current,
      restore: (directory) => calls.push(directory),
      error: () => calls.push('error'),
    })
    await missing!()
    expect(calls).toEqual([...expected])
  }
})

function waitingShell(root = '/repo', saved = root) {
  const controller = new AbortController()
  const requests: string[] = []
  const restored: string[] = []
  const errors: string[] = []
  const state = {
    exists: false,
    stopped: 0,
    connection: (_status: string) => {},
    beforeReply: async () => {},
  }
  const client = {
    connected: true,
    subscribeConnectionState(listener: (status: string) => void) {
      state.connection = listener
      return () => state.stopped++
    },
    async request({ operation }: { operation: { type: string; path: string } }) {
      if (operation.type === 'restoreProjectlessWorkspace') {
        state.exists = true
        return { type: 'workspace', result: { type: 'bool', value: true } }
      }
      if (operation.type !== 'browseDirectory') throw new Error(operation.type)
      requests.push(operation.path)
      const missing = !state.exists && operation.path === root
      await state.beforeReply()
      if (missing)
        throw new WakuRpcError(
          'could not open directory ' + root + ': No such file or directory (os error 2)',
        )
      return { type: 'workspace', result: { type: 'directory' } }
    },
  } as unknown as WakuClient
  const start = missingShellHandler(client, {}, saved, root, {
    workspace: { owner: 'task', signal: controller.signal },
    current: () => true,
    restore: (directory) => restored.push(directory),
    error: (message) => errors.push(message),
  })!
  return { state, start, controller, client, restored, requests, errors }
}

test('a missing workspace root waits for its daemon and resumes only once after restoration', async () => {
  const f = waitingShell('/repo', '/outside')
  await f.start()
  expect(f.requests).toEqual(['/repo'])
  expect(f.errors).toEqual([])
  f.state.exists = true
  invalidateCheckout(waitingShell().client, '/repo', 'task')
  invalidateCheckout(f.client, '/other', 'other')
  expect(f.restored).toEqual([])
  invalidateCheckout(f.client, '/repo', 'task')
  await Bun.sleep(0)
  invalidateCheckout(f.client, '/repo', 'task')
  expect(f.requests).toEqual(['/repo', '/repo', '/outside'])
  expect(f.restored).toEqual(['/outside'])
  expect(f.state.stopped).toBe(1)
})

test('projectless prompt restoration reopens a waiting terminal in its original root', async () => {
  const path = '/home/.goddard/projects/one'
  const f = waitingShell(path)
  await f.start()
  expect(f.restored).toEqual([])
  await ensurePromptWorkspace(
    f.client,
    { id: 'task', workspace: { kind: 'local' } } as AgentSession,
    path,
    '/home/.goddard/projects',
    1,
  )
  await Bun.sleep(0)
  expect(f.restored).toEqual([path])
})

test('coalesce a restore racing the missing directory response and cancel on disposal or host change', async () => {
  for (const mode of ['restored', 'aborted', 'reconnected']) {
    const f = waitingShell()
    const gate = Promise.withResolvers<void>()
    f.state.beforeReply = () => gate.promise
    const started = f.start()
    f.state.exists = true
    if (mode === 'aborted') f.controller.abort()
    if (mode === 'reconnected') {
      f.state.connection('disconnected')
      f.state.connection('connected')
    }
    invalidateCheckout(f.client, '/repo', 'task')
    invalidateCheckout(f.client, '/repo', 'task')
    gate.resolve()
    await started
    expect(f.restored).toEqual(mode === 'restored' ? ['/repo'] : [])
    expect(f.requests).toHaveLength(mode === 'restored' ? 2 : 1)
    expect(f.state.stopped).toBe(1)
  }
})

test('a missing standalone root is never passed to a replacement shell', async () => {
  const f = waitingShell()
  expect(await restoredDirectory(f.client, '/repo', '/repo')).toBeNull()
  expect(await restoredDirectory(f.client, '/outside', '/repo')).toBe('/outside')
})

test('closing a waiting pane or losing its connection releases the workspace subscription', async () => {
  for (const mode of ['closed', 'disconnected']) {
    const f = waitingShell()
    await f.start()
    if (mode === 'closed') f.controller.abort()
    else f.state.connection('disconnected')
    f.state.exists = true
    invalidateCheckout(f.client, '/repo', 'task')
    await Bun.sleep(0)
    expect(f.requests).toEqual(['/repo'])
    expect(f.restored).toEqual([])
    expect(f.state.stopped).toBe(1)
  }
})
