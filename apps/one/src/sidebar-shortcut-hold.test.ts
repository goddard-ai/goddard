import { expect, test } from 'bun:test'
import { createSidebarShortcutHold, sidebarShortcutLabel } from './sidebar-shortcut-hold'

function fixture() {
  const timers: (() => void)[] = []
  const shown: boolean[] = []
  const hold = createSidebarShortcutHold(
    (value) => shown.push(value),
    (callback, delay) => {
      expect(delay).toBe(400)
      return timers.push(callback) as unknown as ReturnType<typeof setTimeout>
    },
    () => {}, // Exercise callbacks already queued when a hold is cancelled.
  )
  const meta = { key: 'Meta', metaKey: true, ctrlKey: false, altKey: false, shiftKey: false }
  return { timers, shown, hold, meta }
}

test('Command alone reveals once per hold, release and window blur invalidate pending timers', () => {
  const { timers, shown, hold, meta } = fixture()
  hold.update(meta, true)
  hold.update(meta, true)
  expect(timers).toHaveLength(1)
  expect(shown).toEqual([])
  hold.update({ ...meta, metaKey: false }, false)
  hold.update(meta, true)
  timers[0]!()
  expect(shown).not.toContain(true)
  timers[1]!()
  expect(shown.at(-1)).toBe(true)
  hold.clear()
  expect(shown.at(-1)).toBe(false)
  hold.update(meta, true)
  hold.clear()
  timers[2]!()
  expect(shown.at(-1)).toBe(false)
})

test('other modifiers suspend the hold but a command chord spends it until release', () => {
  const { timers, shown, hold, meta } = fixture()
  const shift = { ...meta, key: 'Shift' }
  hold.update(meta, true)
  hold.update({ ...shift, shiftKey: true }, true)
  timers[0]!()
  expect(shown).not.toContain(true)
  hold.update(shift, false)
  timers[1]!()
  expect(shown.at(-1)).toBe(true)
  hold.update({ ...meta, key: '1' }, true)
  expect(shown.at(-1)).toBe(false)
  hold.update({ ...shift, shiftKey: true }, true)
  hold.update(shift, false)
  expect(timers).toHaveLength(2)
  hold.update({ ...meta, metaKey: false }, false)
  hold.update(meta, true)
  hold.update({ ...meta, key: 'k' }, true)
  timers[2]!()
  expect(shown.at(-1)).toBe(false)
})

test('tags follow the first nine navigation targets and distinguish the same id on different hosts', () => {
  const remote = JSON.stringify(['host', 'a'])
  const ids = ['planning', remote, 'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h']
  expect(sidebarShortcutLabel(ids, 'planning')).toBe('⌘1')
  expect(sidebarShortcutLabel(ids, remote)).toBe('⌘2')
  expect(sidebarShortcutLabel(ids, 'a')).toBe('⌘3')
  expect(sidebarShortcutLabel(ids, 'g')).toBe('⌘9')
  expect(sidebarShortcutLabel(ids, 'h')).toBeNull()
  expect(sidebarShortcutLabel(ids.slice(1), 'h')).toBe('⌘9')
  expect(sidebarShortcutLabel(ids.slice(1), 'planning')).toBeNull()
})
