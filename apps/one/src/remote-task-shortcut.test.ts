import { expect, test } from 'bun:test'
import { remoteTaskShortcut } from './remote-task-shortcut'

test('remote shortcuts accept Option-modified keys without stealing terminal pins or repeating edits', () => {
  const pin = { key: 'π', code: 'KeyP', altKey: true, shiftKey: false, repeat: false }
  expect(remoteTaskShortcut(pin, false)).toBe('pin')
  expect(remoteTaskShortcut(pin, true)).toBeNull()
  expect(remoteTaskShortcut({ ...pin, repeat: true }, false)).toBeNull()
  expect(remoteTaskShortcut({ ...pin, shiftKey: true }, false)).toBeNull()
  expect(remoteTaskShortcut({ ...pin, key: '¨', code: 'KeyU' }, false)).toBe('unread')
  expect(remoteTaskShortcut({ ...pin, altKey: false, key: 'l', code: 'KeyL' }, true)).toBe(
    'composer',
  )
})
