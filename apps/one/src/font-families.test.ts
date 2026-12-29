import { expect, test } from 'bun:test'
import {
  filterFamilies,
  fontFamilies,
  installedFamilies,
  moveFontCursor,
  restoreFamilies,
  saveFamily,
} from './font-families'
import { defaultFamilies, fontStack } from './font-stack'

test('installed families include both desktop defaults once and search by trimmed substring', () => {
  const names = installedFamilies([' Menlo ', 'JetBrains Mono', 'Arial', 'Menlo', ''])
  expect(names).toEqual(['.SystemUIFont', 'Arial', 'JetBrains Mono', 'Menlo'])
  expect(filterFamilies(names, '  BRAINS mo ')).toEqual(['JetBrains Mono'])
  expect(filterFamilies(names, 'unknown')).toEqual([])
  expect(filterFamilies(names, ' ')).toBe(names)
})

test('a fresh font menu starts at either end and wraps in both directions', () => {
  expect(moveFontCursor(null, 3, true)).toBe(0)
  expect(moveFontCursor(null, 3, false)).toBe(2)
  expect(moveFontCursor(0, 3, false)).toBe(2)
  expect(moveFontCursor(2, 3, true)).toBe(0)
  expect(moveFontCursor(0, 0, true)).toBeNull()
})

test('font resets override imported faces per owner and write errors leave live values alone', () => {
  const base = { uiFontFamily: '  Arial ', codeFontFamily: 'Menlo' }
  const items = new Map<string, string>()
  const store = {
    getItem: (key: string) => items.get(key) ?? null,
    setItem: (key: string, value: string) => {
      items.set(key, value)
    },
  }
  try {
    restoreFamilies('a', base, store)
    expect(fontFamilies.uiFontFamily).toBe('Arial')
    saveFamily('a', 'uiFontFamily', defaultFamilies.uiFontFamily, store)
    saveFamily('a', 'codeFontFamily', 'Monaco', store)
    restoreFamilies('b', base, store)
    expect(fontFamilies.codeFontFamily).toBe('Menlo')
    restoreFamilies('a', base, store)
    expect(fontFamilies).toEqual({ uiFontFamily: '.SystemUIFont', codeFontFamily: 'Monaco' })
    expect(() =>
      saveFamily('a', 'codeFontFamily', 'Courier', {
        setItem() {
          throw Error('denied')
        },
      }),
    ).toThrow('denied')
    expect(fontFamilies.codeFontFamily).toBe('Monaco')
    saveFamily('a', 'codeFontFamily', defaultFamilies.codeFontFamily, store)
    restoreFamilies('a', base, store)
    expect(fontFamilies).toEqual(defaultFamilies)
  } finally {
    Object.assign(fontFamilies, defaultFamilies)
  }
})

test('system and named faces use the same CSS fallbacks in pickers and live views', () => {
  expect(fontStack('.SystemUIFont', true)).toBe('-apple-system, sans-serif')
  expect(fontStack('JetBrains Mono', true)).toBe('"JetBrains Mono", monospace')
  expect(fontStack('A, B', false)).toBe('"A, B", -apple-system, sans-serif')
})
