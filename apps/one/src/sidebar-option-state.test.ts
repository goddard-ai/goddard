import { expect, test } from 'bun:test'
import { createSidebarOptionPeek } from './sidebar-option-state'

test('Option reveals after the desktop delay and release or blur clears it', () => {
  const shown: boolean[] = []
  const callbacks: Array<() => void> = []
  const delays: number[] = []
  const cancelled: number[] = []
  const peek = createSidebarOptionPeek(
    (value) => shown.push(value),
    (callback, delay) => {
      callbacks.push(callback)
      delays.push(delay)
      return callbacks.length as unknown as ReturnType<typeof setTimeout>
    },
    (timer) => {
      cancelled.push(timer as unknown as number)
    },
  )
  peek.update(true)
  peek.update(true)
  expect(delays).toEqual([300])
  expect(shown).toEqual([])
  peek.update(false)
  peek.update(true)
  callbacks[0]!() // A stale timer must not reveal a later hold early.
  expect(shown).toEqual([false])
  callbacks[1]!()
  expect(shown).toEqual([false, true])
  peek.clear()
  expect(shown).toEqual([false, true, false])
  peek.update(true)
  peek.dispose()
  callbacks[2]!()
  expect(shown).toEqual([false, true, false])
  expect(cancelled).toEqual([1, 3])
})
