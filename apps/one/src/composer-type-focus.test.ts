import { expect, test } from 'bun:test'
import { composerTypingText } from './composer-type-focus'

function type(key: string, fields: Partial<KeyboardEvent> = {}, active: Element | null = null) {
  return composerTypingText({ key, ...fields } as KeyboardEvent, active)
}

test('typing outside fields keeps the layout text, including Shift, Option and AltGr', () => {
  for (const key of [' ', 'É', '字', '🙂']) expect(type(key)).toBe(key)
  expect(type('?', { shiftKey: true })).toBe('?')
  expect(type('π', { altKey: true, code: 'KeyP' })).toBe('π')
  expect(type('@', { ctrlKey: true, altKey: true })).toBe('@')
})

test('named keys, control characters, voice chords and handled edits stay out of drafts', () => {
  for (const key of ['', 'Enter', 'Dead', 'F2', 'ArrowLeft', '\n', '\x7f', '\x80', '\ud800'])
    expect(type(key)).toBeUndefined()
  for (const fields of [
    { defaultPrevented: true },
    { isComposing: true },
    { metaKey: true },
    { ctrlKey: true },
    { getModifierState: (name: string) => name === 'Fn' },
    { altKey: true, code: 'Space' },
    { altKey: true, code: 'KeyM' },
  ])
    expect(type('m', fields)).toBeUndefined()
})

test('target and active field both own edits and Space still activates buttons', () => {
  const element = (tag: string) =>
    ({ closest: (selector: string) => (selector.split(', ').includes(tag) ? {} : null) }) as Element
  for (const tag of ['textarea', 'input', '[role="textbox"]', '[data-terminal-drop]', 'webview']) {
    expect(type('x', { target: element(tag) })).toBeUndefined()
    expect(type('x', {}, element(tag))).toBeUndefined()
  }
  expect(type(' ', {}, element('button'))).toBeUndefined()
  expect(type('x', {}, element('button'))).toBe('x')
})
