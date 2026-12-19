import { test, expect } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { terminalCardHeight, terminalCardLocation, watchTerminalRepository } from './terminal-card'
test('card uses the Rust viewport fraction and bounds', () => {
  expect([400, 550, 700, 850, 1300].map(terminalCardHeight)).toEqual([220, 220, 280, 340, 340])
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
    terminalCardLocation('/dev/app/ui/very-long-ancestor-directory-name/src', projects, '/dev/app/ui'),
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
  const seen: Array<string | null> = []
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
  expect(seen).toEqual([null, null, null, '/repo'])
  stop()
})
