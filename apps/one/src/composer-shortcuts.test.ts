import { expect, test } from 'bun:test'
import { composerMatcher, composerShortcuts, keybindingsLimit } from './composer-shortcuts'

function profile(overrides: unknown[], schema_version = 1) {
  return new TextEncoder().encode(JSON.stringify({ schema_version, overrides }))
    .buffer as ArrayBuffer
}
const focus = { command_id: 'workspace.focus_composer' }
const unbind = { ...focus, operation: 'unbind' }
const chord = {
  ...focus,
  operation: 'replace',
  sequence: [
    ['secondary', 'k'],
    ['ctrl', 'j'],
  ],
}
function key(key: string, metaKey = true, ctrlKey = false) {
  return { key, metaKey, ctrlKey, shiftKey: false, altKey: false } as KeyboardEvent
}

test('desktop defaults survive corrupt, oversized, newer and unrelated profiles', () => {
  for (const data of [
    undefined,
    new ArrayBuffer(3),
    new ArrayBuffer(keybindingsLimit + 1),
    profile([unbind], 2),
    profile(Array(5001).fill(unbind)),
    profile([
      { ...unbind, platforms: ['linux'] },
      { ...unbind, command_id: 'workspace.add_to_chat' },
    ]),
  ]) {
    const match = composerMatcher(composerShortcuts(data))
    expect(match(key('L'), 'local')).toBe('focus')
    expect(match(key('l', false, true), 'local')).toBeUndefined()
  }
})

test('replacement chords expire, restart on mismatch and cannot cross task boundaries', () => {
  const match = composerMatcher(composerShortcuts(profile([chord])))
  expect(match(key('l'), 'a', 0)).toBeUndefined()
  expect(match(key('k'), 'a', 1)).toBe('prefix')
  expect(match(key('j', false, true), 'b', 2)).toBeUndefined()
  expect(match(key('k'), 'b', 3)).toBe('prefix')
  expect(match(key('j', false, true), 'b', 1003)).toBeUndefined()
  expect(match(key('k'), 'b', 1010)).toBe('prefix')
  expect(match(key('k'), 'b', 1020)).toBe('prefix')
  expect(match(key('Control'), 'b', 1030)).toBeUndefined()
  expect(match(key('j', false, true), 'b', 1040)).toBe('focus')
  expect(match(key('j', false, true), 'b', 1050)).toBeUndefined()
})

test('unbinding removes the default while WebKit receives only applicable additions', () => {
  const add = {
    ...focus,
    operation: 'add',
    platforms: ['macos'],
    sequence: [['cmd', 'shift', 'left']],
  }
  const data = profile([
    unbind,
    { ...add, context: 'WireframePreview' },
    { ...add, context: 'Terminal' },
  ])
  expect(composerShortcuts(data)).toEqual([])
  expect(composerShortcuts(data, 'WireframePreview')).toEqual([
    [
      {
        key: 'left',
        platform: true,
        control: false,
        shift: true,
        alt: false,
        function: false,
      },
    ],
  ])
  const match = composerMatcher(composerShortcuts(profile([add])))
  expect(match(key('l'), 'a')).toBe('focus')
  expect(match({ ...key('ArrowLeft'), shiftKey: true } as KeyboardEvent, 'a')).toBe('focus')
})

test('an open menu cannot begin or finish a composer chord', () => {
  let blocked = true
  const match = composerMatcher(composerShortcuts(profile([chord])), () => blocked)
  expect(match(key('k'), 'local')).toBeUndefined()
  blocked = false
  expect(match(key('j', false, true), 'local')).toBeUndefined()
  expect(match(key('k'), 'local')).toBe('prefix')
  blocked = true
  expect(match(key('j', false, true), 'local')).toBeUndefined()
})
