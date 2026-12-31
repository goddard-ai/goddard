import { expect, test } from 'bun:test'
import { composerRouting, composerTypingText, outsideComposerEnter } from './composer-type-focus'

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

test('outside Enter sends once, Command-Enter steers and interactive controls retain both', () => {
  const key = { key: 'Enter' } as KeyboardEvent
  expect(outsideComposerEnter(key, null)).toBe('send')
  expect(outsideComposerEnter({ ...key, metaKey: true }, null)).toBe('steer')
  for (const fields of [
    { key: 'a' },
    { repeat: true },
    { defaultPrevented: true },
    { isComposing: true },
    { altKey: true },
    { ctrlKey: true },
    { shiftKey: true },
    { getModifierState: () => true },
  ])
    expect(outsideComposerEnter({ ...key, ...fields }, null)).toBeUndefined()
  for (const tag of [
    'button',
    'a',
    'textarea',
    '[role="tab"]',
    '[role="treeitem"]',
    '[contenteditable]',
    '[data-terminal-drop]',
    'webview',
    '[tabindex="0"]',
  ]) {
    const owner = {
      closest: (selector: string) => (selector.split(', ').includes(tag) ? {} : null),
    } as Element
    expect(outsideComposerEnter({ ...key, target: owner }, null)).toBeUndefined()
    expect(outsideComposerEnter({ ...key, metaKey: true }, owner)).toBeUndefined()
  }
})

test('typing follows focus while Enter prefers panel content or the last panel send', () => {
  const routing = composerRouting()
  const client = {}
  const main = { taskId: 'main', client, empty: () => false }
  const panel = { taskId: 'child', client, empty: () => true }
  expect(routing.typing(main, panel)).toBe(main)
  routing.focus(panel)
  expect(routing.typing(main, panel)).toBe(panel)
  expect(routing.enter(main, panel)).toBe(main)
  const staged = { ...panel, empty: () => false }
  routing.focus()
  expect(routing.typing(main, staged)).toBe(main)
  expect(routing.enter(main, staged)).toBe(staged)
  routing.submit(panel)
  expect(routing.enter(main, panel)).toBe(panel)
  routing.submit()
  expect(routing.enter(main, panel)).toBe(main)
})

test('hidden panels, other tabs and another host with the same task ID never inherit key ownership', () => {
  const routing = composerRouting()
  const main = { taskId: 'main', client: {}, empty: () => false }
  const panel = { taskId: 'child', client: main.client, empty: () => true }
  routing.focus(panel)
  routing.submit(panel)
  for (const replacement of [undefined, { ...panel, taskId: 'other' }, { ...panel, client: {} }]) {
    expect(routing.typing(main, replacement)).toBe(main)
    expect(routing.enter(main, replacement)).toBe(main)
  }
})
