import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { applyTerminalShellEvent, initialTerminalShell } from './terminal-shell-state'
import { captureTerminalFocus, TerminalCheckout, type CheckoutTarget } from './terminal-checkout'

function fixture(path = "/root/it's here", remote: string | null = 'release') {
  const calls: unknown[] = []
  const writes: string[] = []
  let repository = '/feature'
  const client = {
    async request({ operation }: { operation: { type: string } }) {
      calls.push(operation)
      return {
        type: 'workspace',
        result:
          operation.type === 'inspectBranchMetadata'
            ? {
                type: 'branchMetadata',
                snapshot: {
                  repository,
                  remote_default: remote,
                  branches: [{ name: 'master' }, { name: 'main' }],
                },
              }
            : {
                type: 'repoWorktrees',
                entries: [
                  { path, isMain: true, branch: 'main' },
                  { path: '/release', branch: 'release' },
                ],
              },
      }
    },
  } as unknown as WakuClient
  let shell = initialTerminalShell('/feature/sub', false)
  let checkout = new TerminalCheckout(client, shell)
  function reconnect() {
    shell = applyTerminalShellEvent(shell, { type: 'disconnected' })
    checkout = new TerminalCheckout(client, shell)
  }
  async function navigate(target: CheckoutTarget, mode = 'plain') {
    const apply = await checkout.prepare(
      target,
      async () => mode,
      async (data) => {
        writes.push(data)
      },
    )
    await apply()
  }
  function move(path: string) {
    repository = path
    const { event } = checkout.observe({ type: 'cwd', path })
    shell = applyTerminalShellEvent(shell, event)
  }
  return {
    navigate,
    move,
    reconnect,
    get checkout() {
      return checkout
    },
    calls,
    writes,
  }
}

test('primary escapes paths and previous returns to the source root only after shell confirmation', async () => {
  const f = fixture()
  await f.navigate('primary', 'bracketed')
  expect(f.calls).toEqual([
    { type: 'inspectBranchMetadata', cwd: '/feature/sub', identity_only: false },
    { type: 'listWorktrees', cwd: '/feature/sub', skip_status: true },
  ])
  expect(f.writes).toEqual(['\x03', "\x1b[200~cd -- '/root/it'\\''s here'\x1b[201~", '\r'])
  await expect(f.navigate('previous')).rejects.toThrow('no previous')
  f.move("/root/it's here")
  await f.navigate('previous')
  expect(f.writes.slice(-3)).toEqual(['\x03', "cd -- '/feature'", '\r'])
  expect(f.calls).toHaveLength(4)
})

test('default prefers the remote, falls back to main, and never creates a checkout', async () => {
  const f = fixture()
  await f.navigate('default')
  expect(f.writes[1]).toBe("cd -- '/release'")
  const local = fixture('/main', null)
  await local.navigate('default')
  expect(local.writes[1]).toBe("cd -- '/main'")
  await expect(fixture('/main', 'other').navigate('default')).rejects.toThrow(
    'no existing checkout',
  )
})

test('stale, busy, full-screen and unsafe checkouts write nothing', async () => {
  const f = fixture('/injected\ncommand')
  await expect(f.navigate('primary')).rejects.toThrow('control characters')
  await expect(f.navigate('default', 'alternate')).rejects.toThrow('full-screen')
  const pending = f.navigate('default')
  f.move('/elsewhere')
  await expect(pending).rejects.toThrow('directory changed')
  f.checkout.observe({ type: 'begin' })
  await expect(f.navigate('default')).rejects.toThrow('idle shell')
  expect(f.writes).toEqual([])
})

test('only a confirmed checkout survives renderer replacement as the previous worktree', async () => {
  const f = fixture('/main')
  await f.navigate('primary')
  f.reconnect()
  f.move('/main')
  await expect(f.navigate('previous')).rejects.toThrow('no previous')

  await f.navigate('default')
  f.move('/release')
  f.move('/release/sub')
  f.reconnect()
  await f.navigate('previous')
  expect(f.calls.at(-1)).toMatchObject({ cwd: '/release/sub' })
  expect(f.writes.slice(-3)).toEqual(['\x03', "cd -- '/main'", '\r'])
})

test('picker dismissal only restores the same terminal renderer', () => {
  const calls: string[] = []
  const panes = new Map([['split', { restoreFocus: () => calls.push('original') }]])
  const restore = captureTerminalFocus(panes, 'split')
  restore()
  panes.set('split', { restoreFocus: () => calls.push('replacement') })
  restore()
  const later = captureTerminalFocus(panes, 'split')
  panes.clear()
  later()
  expect(calls).toEqual(['original'])
})
