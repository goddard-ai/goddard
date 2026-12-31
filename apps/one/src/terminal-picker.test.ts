import { expect, test } from 'bun:test'
import { pickerHandoff, type PickerAction } from './terminal-picker'

test('only the opening terminal can finish the same live picker gesture', () => {
  const seen: PickerAction[] = []
  let cursor: object | null = null
  let allowed = false
  const send = pickerHandoff(
    () => cursor,
    (step) => {
      seen.push(step)
      cursor = step === 'cancel' || step === 'release' ? null : {}
    },
    () => allowed,
  )
  send('cycle', 'left')
  allowed = true
  send('release', 'left')
  expect(seen).toEqual([])
  send('cycle', 'left')
  send('down', 'right')
  send('release', 'right')
  send('up', 'left')
  send('release', 'left')
  send('release', 'left')
  expect(seen).toEqual(['cycle', 'up', 'release'])
  send('cycle', 'left')
  cursor = {}
  send('release', 'left')
  send('confirm', 'left')
  expect(seen.at(-1)).toBe('cycle')
})
