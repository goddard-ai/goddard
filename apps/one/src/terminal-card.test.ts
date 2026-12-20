import { test, expect } from 'bun:test'
import type { WakuClient } from '@waku/client'
import {
  terminalCardHeight,
  terminalCardLocation,
  terminalFallbackLocation,
  watchTerminalPackage,
  watchTerminalRepository,
  type TerminalRepository,
  type TerminalPackageInfo,
} from './terminal-card'
test('card uses the Rust viewport fraction and bounds', () => {
  expect([400, 550, 700, 850, 1300].map(terminalCardHeight)).toEqual([220, 220, 280, 340, 340])
})
test('package lookup refreshes on reconnect and discards the old daemon reply', async () => {
  let listener = () => {}
  const replies: Array<(value: unknown) => void> = []
  const requests: unknown[] = []
  const client = {
    connected: true,
    subscribeConnectionState(callback: () => void) {
      listener = callback
      callback()
      return () => {}
    },
    request(request: unknown) {
      requests.push(request)
      return new Promise((resolve) => replies.push(resolve))
    },
  }
  const seen: Array<TerminalPackageInfo | null> = []
  const stop = watchTerminalPackage(client as unknown as WakuClient, '/project/src', (name) =>
    seen.push(name),
  )
  client.connected = false
  listener()
  client.connected = true
  listener()
  replies[0]!({ type: 'workspace', result: { type: 'terminalPackage', name: 'old' } })
  replies[1]!({
    type: 'workspace',
    result: { type: 'terminalPackage', name: '@scope/new', shell: 'zsh', home: '/home/new' },
  })
  await Bun.sleep(0)
  expect(requests[0]).toEqual({
    type: 'workspace',
    operation: { type: 'inspectTerminalPackage', cwd: '/project/src' },
  })
  expect(seen).toEqual([null, null, null, { name: '@scope/new', shell: 'zsh', home: '/home/new' }])
  stop()
})
test('non-repository terminal labels use the owning host home and fold complete ancestors', () => {
  expect(terminalFallbackLocation('/Users/alec/work', 'zsh', '/Users/alec')).toBe('zsh ~/work')
  expect(terminalFallbackLocation('/Users/alec-other/work', 'zsh', '/Users/alec')).toBe(
    'zsh /Users/alec-other/work',
  )
  expect(
    terminalFallbackLocation(
      '/Users/alec/a-very-long-ancestor-name/project',
      'bash',
      '/Users/alec',
    ),
  ).toBe('bash …/project')
  expect(terminalFallbackLocation('/var/log', null, '/')).toBe('~/var/log')
  expect(terminalFallbackLocation('/outside', null, null)).toBe('/outside')
})
test('package responses from an older daemon have no invented shell or home', async () => {
  const client = {
    connected: true,
    subscribeConnectionState(callback: () => void) {
      callback()
      return () => {}
    },
    async request() {
      return { type: 'workspace', result: { type: 'terminalPackage', name: 'pkg' } }
    },
  }
  const seen: Array<TerminalPackageInfo | null> = []
  const stop = watchTerminalPackage(client as unknown as WakuClient, '/remote', (value) =>
    seen.push(value),
  )
  await Bun.sleep(0)
  expect(seen.at(-1)).toEqual({ name: 'pkg', shell: null, home: null })
  stop()
})
test('location uses the deepest project, folds long ancestors and excludes sibling prefixes', () => {
  const projects = [
    { path: '/dev/app', name: 'Outer' },
    { path: '/dev/app/ui', name: 'One' },
  ]
  expect(terminalCardLocation('/dev/app/ui/src', projects, '/dev/app/ui')).toBe('One/src')
  expect(terminalCardLocation('/dev/app/ui', projects, '/dev/app/ui')).toBe('One')
  expect(terminalCardLocation('/dev/apple/lib', projects, null)).toBe('lib')
  expect(
    terminalCardLocation(
      '/dev/app/ui/very-long-ancestor-directory-name/src',
      projects,
      '/dev/app/ui',
    ),
  ).toBe('One/…/src')
  expect(terminalCardLocation('/', projects, null)).toBe('/')
  expect(terminalCardLocation('/other/repo/src', projects, '/other/repo')).toBe('repo/src')
  expect(terminalCardLocation('/dev/app/ui/src', projects, null)).toBe('src')
  expect(terminalCardLocation('/dev/app/ui/src', projects, '/unrelated')).toBe('src')
})

test('repository lookup discards an earlier connection and refreshes after reconnect', async () => {
  let listener = () => {}
  const responses: Array<(value: unknown) => void> = []
  const client = {
    connected: true,
    subscribeConnectionState(callback: () => void) {
      listener = callback
      callback()
      return () => {
        listener = () => {}
      }
    },
    request: () => new Promise((resolve) => responses.push(resolve)),
  }
  const seen: Array<TerminalRepository | null> = []
  const stop = watchTerminalRepository(client as unknown as WakuClient, '/repo/src', (root) =>
    seen.push(root),
  )
  client.connected = false
  listener()
  client.connected = true
  listener()
  responses[0]!({
    type: 'workspace',
    result: { type: 'branchMetadata', snapshot: { repository: '/old' } },
  })
  responses[1]!({
    type: 'workspace',
    result: { type: 'branchMetadata', snapshot: { repository: '/repo' } },
  })
  await Bun.sleep(0)
  expect(seen).toEqual([null, null, null, { root: '/repo', name: null }])
  stop()
})

test('terminal location uses the linked worktree name and ignores late replies after disconnect', async () => {
  let listener = () => {}
  let resolveList!: (value: unknown) => void
  const client = {
    connected: true,
    subscribeConnectionState(callback: () => void) {
      listener = callback
      callback()
      return () => {}
    },
    request({ operation }: any) {
      if (operation.type === 'inspectBranchMetadata')
        return Promise.resolve({
          type: 'workspace',
          result: {
            type: 'branchMetadata',
            snapshot: {
              repository: '/dev/worktrees/repo/feature/repo',
              current: 'topic',
            },
          },
        })
      return new Promise((resolve) => {
        resolveList = resolve
      })
    },
  }
  const seen: Array<TerminalRepository | null> = []
  const stop = watchTerminalRepository(
    client as unknown as WakuClient,
    '/dev/worktrees/repo/feature/repo/src',
    (value) => seen.push(value),
  )
  await Bun.sleep(0)
  resolveList({
    type: 'workspace',
    result: {
      type: 'repoWorktrees',
      entries: [{ path: '/dev/worktrees/repo/feature/repo', isMain: false }],
    },
  })
  await Bun.sleep(0)
  expect(seen.at(-1)).toEqual({ root: '/dev/worktrees/repo/feature/repo', name: 'feature' })
  listener()
  await Bun.sleep(0)
  client.connected = false
  listener()
  resolveList({
    type: 'workspace',
    result: {
      type: 'repoWorktrees',
      entries: [{ path: '/dev/worktrees/repo/feature/repo', isMain: false }],
    },
  })
  await Bun.sleep(0)
  expect(seen.at(-1)).toBeNull()
  stop()
})

test('primary checkouts retain the branch label and ordinary linked worktrees use their directory', async () => {
  for (const [root, isMain, expected] of [
    ['/repo', true, 'topic'],
    ['/checkouts/feature', false, 'feature'],
  ] as const) {
    const client = {
      connected: true,
      subscribeConnectionState(callback: () => void) {
        callback()
        return () => {}
      },
      async request({ operation }: any) {
        return operation.type === 'inspectBranchMetadata'
          ? {
              type: 'workspace',
              result: { type: 'branchMetadata', snapshot: { repository: root, current: 'topic' } },
            }
          : {
              type: 'workspace',
              result: { type: 'repoWorktrees', entries: [{ path: root, isMain }] },
            }
      },
    }
    const seen: Array<TerminalRepository | null> = []
    const stop = watchTerminalRepository(client as unknown as WakuClient, root, (value) =>
      seen.push(value),
    )
    await Bun.sleep(0)
    expect(seen.at(-1)).toEqual({ root, name: expected })
    stop()
  }
})
