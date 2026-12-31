import { expect, test } from 'bun:test'
import { draftCycle, fileShortcuts, usageShortcuts } from './file-shortcuts'

function key(key: string, flags: Partial<KeyboardEvent> = {}) {
  return {
    key,
    metaKey: true,
    shiftKey: false,
    altKey: false,
    ctrlKey: false,
    ...flags,
  } as KeyboardEvent
}

test('file commands and usage honor replacements, unbinding and chord cancellation', () => {
  const bytes = new TextEncoder().encode(
    JSON.stringify({
      overrides: [
        { command_id: 'app.new_task', operation: 'replace', sequence: [['ctrl', 'y']] },
        { command_id: 'app.new_task_in', operation: 'unbind' },
        { command_id: 'app.new_project', operation: 'replace', sequence: [['cmd', 'o'], ['p']] },
        { command_id: 'app.usage_panel', operation: 'replace', sequence: [['cmd', 'i']] },
      ],
    }),
  ).buffer
  const files = fileShortcuts(bytes)
  expect(files.match(key('n'))).toBeNull()
  expect(files.match(key('n', { shiftKey: true }))).toBeNull()
  expect(files.match(key('y', { ctrlKey: true, metaKey: false }))).toBe('newTask')
  expect(files.match(key('o'))).toBe('prefix')
  files.reset()
  expect(files.match(key('p', { metaKey: false }))).toBeNull()
  expect(files.match(key('o'))).toBe('prefix')
  expect(files.match(key('p', { metaKey: false }))).toBe('newProject')
  const usage = usageShortcuts(bytes)
  expect(usage.match(key('u'))).toBeNull()
  expect(usage.match(key('i'))).toBe('usage')
})

test('draft cycling follows the actual opening modifiers and reverses with Shift', () => {
  const chord = key('¥', { code: 'KeyY', altKey: true, metaKey: false })
  const cycle = draftCycle(chord)
  expect(cycle.direction(chord)).toBe('forward')
  expect(cycle.direction({ ...chord, shiftKey: true })).toBe('reverse')
  expect(cycle.direction(key('n'))).toBeNull()
  expect(cycle.held(chord)).toBeTrue()
  expect(cycle.held({ ...chord, altKey: false })).toBeFalse()
  const bare = key('n', { metaKey: false })
  expect(draftCycle(bare).direction(bare)).toBeNull()
})
