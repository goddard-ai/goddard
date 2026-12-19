import { expect, test } from 'bun:test'
import { adjustFonts, defaultFonts, fontAction, storedFonts } from './desktop-font'

test('desktop and terminal recognize only the shared font bindings', () => {
  const event = {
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
