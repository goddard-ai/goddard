import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { TerminalSession } from './terminal-session'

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
