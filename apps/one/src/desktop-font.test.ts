import { terminalShortcutMatcher, terminalShortcuts } from './terminal-shortcuts'
import { terminalGridBindings, terminalGridMatcher } from './terminal-find-shortcuts'
import { expect, test } from 'bun:test'
import { adjustFonts, defaultFonts, isFontAction, storedFonts } from './desktop-font'

test('desktop and terminal recognize only the shared font bindings', () => {
  const keys = terminalShortcutMatcher(terminalShortcuts())
  const fontAction = (event: Parameters<typeof keys.match>[0]) => keys.match(event, false, 'fonts')
  const event = {
    code: 'Equal',
    repeat: false,
    key: '=',
    metaKey: true,
    shiftKey: false,
    altKey: false,
    ctrlKey: false,
    isComposing: false,
    defaultPrevented: false,
  }
  expect(fontAction(event)).toBe('increase')
  expect(fontAction({ ...event, shiftKey: true, key: '+' })).toBe('increase')
  expect(fontAction({ ...event, key: '-' })).toBe('decrease')
  expect(fontAction({ ...event, key: '0' })).toBe('reset')
  for (const changes of [
    { key: '0', shiftKey: true },
    { key: 'a' },
    { altKey: true },
    { ctrlKey: true },
    { isComposing: true },
    { defaultPrevented: true },
    { metaKey: false },
  ]) {
    expect(fontAction({ ...event, ...changes })).toBeNull()
  }
})
test('each surface steps past its own preset and holds at the ends', () => {
  const current = { uiFontSize: 16, codeFontSize: 13.5, terminalFontSize: 20 }
  expect(adjustFonts(current, 'increase')).toEqual({
    uiFontSize: 18,
    codeFontSize: 14,
    terminalFontSize: 20,
  })
  expect(adjustFonts(current, 'decrease')).toEqual({
    uiFontSize: 15,
    codeFontSize: 13,
    terminalFontSize: 18,
  })
  const reset = adjustFonts(current, 'reset')
  expect(reset).toEqual(defaultFonts)
  expect(adjustFonts(reset, 'decrease')).toEqual({
    uiFontSize: 13,
    codeFontSize: 12,
    terminalFontSize: 12,
  })
  expect(adjustFonts({ ...current, codeFontSize: 11 }, 'decrease').codeFontSize).toBe(11)
})
test('One restores only complete valid overrides and falls back to imported preferences', () => {
  const base = { uiFontSize: 18, codeFontSize: 17, terminalFontSize: 15 }
  for (const raw of [
    null,
    '{',
    '{}',
    JSON.stringify({ ...base, codeFontSize: 90 }),
    JSON.stringify({ ...base, terminalFontSize: '16' }),
  ])
    expect(storedFonts(raw, base)).toEqual(base)
  expect(storedFonts(JSON.stringify(defaultFonts), base)).toEqual(defaultFonts)
})

test('individual size commands preserve independent sizes and relink matching code and terminal text', () => {
  const base = { uiFontSize: 16, codeFontSize: 13, terminalFontSize: 13 }
  expect(adjustFonts(base, 'uiDecrease')).toEqual({ ...base, uiFontSize: 15 })
  expect(adjustFonts(base, 'uiIncrease')).toEqual({ ...base, uiFontSize: 18 })
  expect(adjustFonts(base, 'codeIncrease')).toEqual({
    ...base,
    codeFontSize: 14,
    terminalFontSize: 14,
  })
  const independent = adjustFonts(base, 'terminalDecrease')
  expect(independent).toEqual({ ...base, terminalFontSize: 12 })
  expect(adjustFonts(independent, 'codeIncrease')).toEqual({ ...independent, codeFontSize: 14 })
  const linked = adjustFonts(independent, 'terminalIncrease')
  expect(adjustFonts(linked, 'codeDecrease')).toEqual({
    ...base,
    codeFontSize: 12,
    terminalFontSize: 12,
  })
  expect(adjustFonts(independent, 'increase')).toEqual({
    uiFontSize: 18,
    codeFontSize: 14,
    terminalFontSize: 13,
  })
})

test('desktop and WebKit share profile overrides, repeat handling and conflicts', () => {
  const bytes = new TextEncoder().encode(
    JSON.stringify({
      schema_version: 1,
      overrides: [
        { command_id: 'font.all_increase', operation: 'unbind', context: '!Browser' },
        { command_id: 'font.terminal_increase', operation: 'add', sequence: [['secondary', '=']] },
        { command_id: 'font.ui_decrease', operation: 'add', sequence: [['cmd', 'y'], ['u']] },
        { command_id: 'font.code_decrease', operation: 'add', sequence: [['cmd', 'y'], ['c']] },
        { command_id: 'font.terminal_decrease', operation: 'add', sequence: [['cmd', 'w']] },
      ],
    }),
  ).buffer as ArrayBuffer
  const desktop = terminalShortcutMatcher(terminalShortcuts(bytes))
  const grid = terminalGridMatcher(JSON.parse(JSON.stringify(terminalGridBindings(bytes))))
  const event = {
    key: '=',
    code: 'Equal',
    repeat: false,
    metaKey: true,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    defaultPrevented: false,
    isComposing: false,
  }
  for (const match of [
    (key: typeof event) => desktop.match(key, false),
    (key: typeof event) => grid.match(key, false, true),
    (key: typeof event) => grid.match(key, false, false),
  ]) {
    expect(match(event)).toBe('terminalIncrease')
    expect(match({ ...event, repeat: true })).toBe('terminalIncrease')
    expect(match({ ...event, key: '+', shiftKey: true })).toBeNull()
    expect(match({ ...event, key: 'w' })).toBe('prefix')
    expect(match({ ...event, key: 'y' })).toBe('prefix')
    expect(match({ ...event, key: 'u', metaKey: false })).toBe('uiDecrease')
    expect(match({ ...event, key: 'y' })).toBe('prefix')
    expect(match({ ...event, key: 'c', metaKey: false })).toBe('codeDecrease')
    expect(match({ ...event, key: '0' })).toBe('reset')
  }
  expect(isFontAction('terminalIncrease')).toBeTrue()
  expect(isFontAction('toString')).toBeFalse()
  expect(isFontAction('close')).toBeFalse()
  expect(isFontAction({})).toBeFalse()
})
