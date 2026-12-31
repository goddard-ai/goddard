import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { beginGitOperation } from './git-operation'
import { terminalGitDirectory, watchTerminalGitRoot, type TerminalGitRoot } from './terminal-git'

test('standalone Git waits for its own daemon and rejects late roots across reconnects and pane changes', async () => {
  let changed = (_state: string) => {}
  const requests: unknown[] = []
  const replies: Array<(root: string | null) => void> = []
  const daemon = {
    connected: true,
    subscribeConnectionState(listener: typeof changed) {
      changed = listener
      listener('connected')
      return () => {
        changed = () => {}
      }
    },
    request(command: unknown) {
      requests.push(command)
      return new Promise((resolve) =>
        replies.push((repository) =>
          resolve({
            type: 'workspace',
            result: { type: 'branchMetadata', snapshot: repository && { repository } },
          }),
        ),
      )
    },
  }
  const client = daemon as unknown as WakuClient
  const results: (TerminalGitRoot | null)[] = []
  const stop = watchTerminalGitRoot(client, 'pane', '/work/sub', (value) => results.push(value))
  expect(results).toEqual([null])
  expect(requests).toEqual([
    {
      type: 'workspace',
      operation: { type: 'inspectBranchMetadata', cwd: '/work/sub', identity_only: true },
    },
  ])
  daemon.connected = false
  changed('disconnected')
  daemon.connected = true
  changed('connected')
  replies[1]!('/work')
  replies[0]!('/obsolete')
  await Bun.sleep(0)
  const target = results.at(-1)!
  expect(target.root).toBe('/work')
  expect(target.scope).toBe('pane')
  expect(target.client).toBe(client)
  expect(target.current()).toBe(true)
  changed('connected')
  expect(target.current()).toBe(false)
  replies[2]!(null)
  await Bun.sleep(0)
  expect(results.at(-1)).toBeNull()
  changed('connected')
  stop()
  replies[3]!('/other')
  await Bun.sleep(0)
  expect(results.at(-1)).toBeNull()
})

test('terminal subdirectories share the root checkout while older receipts stay recoverable', () => {
  const records = new Map<string, string>()
  const storage = { getItem: (key: string) => records.get(key) ?? null }
  const nested = JSON.stringify(['local', '/repo/src'])
  const root = JSON.stringify(['local', '/repo'])
  const pick = () => terminalGitDirectory(storage, 'local', '/repo/src', '/repo')
  expect(pick()).toBe('/repo')
  const finish = beginGitOperation(nested)!
  try {
    expect(pick()).toBeNull()
  } finally {
    finish()
  }
  for (const prefix of ['goddard.one.pending-commit:', 'goddard.one.pending-sync:']) {
    records.set(prefix + nested, 'pending')
    expect(pick()).toBe('/repo/src')
    expect(terminalGitDirectory(storage, 'ssh', '/repo/src', '/repo')).toBe('/repo')
    const release = beginGitOperation(root)!
    try {
      expect(pick()).toBeNull()
    } finally {
      release()
    }
    records.set(prefix + root, 'pending')
    expect(pick()).toBeNull()
    records.delete(prefix + nested)
    expect(pick()).toBe('/repo')
    records.clear()
  }
})
