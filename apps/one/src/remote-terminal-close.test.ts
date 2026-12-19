import { expect, test } from 'bun:test'
import { finishRemoteTerminalClose } from './remote-terminal-close'
import type { createTerminalCloseQueue } from './terminal-close-queue'

test('close intents remain held when saving the updated layout fails', () => {
  const calls: string[] = []
  const queue = {
    confirm: () => calls.push('confirm'),
    release: () => calls.push('release'),
  } as unknown as ReturnType<typeof createTerminalCloseQueue>
  for (const closed of [true, false]) {
    expect(
      finishRemoteTerminalClose('id', closed, queue, () => {
        throw Error('disk')
      }),
    ).toBe(false)
    expect(calls).toEqual([])
    expect(finishRemoteTerminalClose('id', closed, queue, () => calls.push('save'))).toBe(true)
    expect(calls.splice(0)).toEqual(['save', closed ? 'confirm' : 'release'])
  }
})
