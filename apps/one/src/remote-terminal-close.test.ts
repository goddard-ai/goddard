import { expect, test } from 'bun:test'
import { activateRemoteCloseRecovery, finishRemoteTerminalClose } from './remote-terminal-close'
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

test('restart writes the filtered layout before enabling pending close retries', () => {
  const calls: string[] = []
  expect(() =>
    activateRemoteCloseRecovery(
      () => {
        throw Error('storage')
      },
      () => calls.push('connect'),
    ),
  ).toThrow()
  expect(calls).toEqual([])
  activateRemoteCloseRecovery(
    () => calls.push('save'),
    () => calls.push('connect'),
  )
  expect(calls).toEqual(['save', 'connect'])
})
