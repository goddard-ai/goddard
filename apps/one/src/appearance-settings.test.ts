import { expect, test } from 'bun:test'
import { appearanceIcons } from '../scripts/command-icons'
import { terminalPalettes } from '../scripts/terminal-palettes'
import {
  appearanceRows,
  desktopTheme,
  previewTheme,
  restoreTheme,
  saveTheme,
} from './appearance-settings'
import { defaultFonts, storedFonts } from './desktop-font'
import { desktopFonts, setDesktopFontSize } from './desktop-font-store'
import { paletteSettings } from './palette-settings'
import { readWorkspaceOverrides, saveWorkspaceEdit } from './workspace-settings'

const base = { mode: 'system' as const, light: 'github_light', dark: 'kanso_zen' }
function storage() {
  const values = new Map<string, string>()
  return {
    values,
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value)
    },
  }
}

test('theme preview is temporary and committing a palette preserves mode and the other slot', () => {
  const db = storage()
  restoreTheme('local', base, db)
  previewTheme('dark', 'rose_pine_moon')
  expect(desktopTheme.preview).toEqual({ ...base, mode: 'dark', dark: 'rose_pine_moon' })
  expect(desktopTheme.saved).toEqual(base)
  expect(db.values.size).toBe(0)
  previewTheme('light', 'kanso_pearl')
  expect(desktopTheme.preview).toEqual({ ...base, mode: 'light', light: 'kanso_pearl' })
  saveTheme('local', 'light', 'kanso_pearl', db)
  expect(desktopTheme.preview).toBeNull()
  expect(desktopTheme.saved).toEqual({ ...base, light: 'kanso_pearl' })
  saveTheme('local', 'mode', 'dark', db)
  restoreTheme('other', base, db)
  expect(desktopTheme.saved).toEqual(base)
  restoreTheme('local', { ...base, dark: 'zenburn_dark' }, db)
  expect(desktopTheme.saved).toEqual({ mode: 'dark', light: 'kanso_pearl', dark: 'zenburn_dark' })
})

test('invalid, cross-slot and unavailable theme preferences do not replace usable defaults', () => {
  const db = storage()
  restoreTheme('a', { mode: 'light', light: 'github_dark', dark: 'future' }, db)
  expect(desktopTheme.saved).toEqual({ mode: 'light', light: 'light', dark: 'dark' })
  expect(() => saveTheme('a', 'light', 'constructor', db)).toThrow()
  previewTheme('dark', 'github_dark')
  expect(() =>
    saveTheme('a', 'dark', 'github_dark', {
      setItem() {
        throw Error('full')
      },
    }),
  ).toThrow('full')
  expect(desktopTheme.preview).toBeNull()
  expect(desktopTheme.saved.dark).toBe('dark')
  restoreTheme('a', base, {
    getItem() {
      throw Error('unavailable')
    },
  })
  expect(desktopTheme.saved).toEqual(base)
})

test('all desktop palettes are selectable, backed by CSS and terminal colors, with original settings icons', async () => {
  const source = await Bun.file(new URL('../../../crates/waku-ui/src/theme.rs', import.meta.url)).text()
  const css = await Bun.file(new URL('../app/theme-palettes.css', import.meta.url)).text()
  const rows = appearanceRows('en', '', defaultFonts)
  const names: string[] = []
  for (const side of ['light', 'dark'] as const) {
    const options = rows.find((row) => row.field === side)!.options
    expect(options.length).toBe(side === 'light' ? 8 : 10)
    for (const { value } of options) {
      names.push(value)
      if (value !== side) expect(css).toContain('data-' + side + "-palette='" + value + "'")
    }
  }
  expect(names.sort()).toEqual(Object.keys(terminalPalettes(source)).sort())
  expect(await appearanceIcons()).toBe(
    await Bun.file(new URL('./appearance-icons.tsx', import.meta.url)).text(),
  )
})

test('localized palette links and palette names locate settings including nonstandard imported font sizes', () => {
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    const results = paletteSettings(
      locale,
      {
        computerUse: false,
        integrations: false,
        friends: false,
        sound: false,
        external: false,
        listener: null,
        debugBuild: false,
        open() {},
      },
      true,
    )
    const links = results.filter((row) => row.page === 'appearance' && row.query)
    expect(links).toHaveLength(14)
    for (const link of links)
      expect(
        appearanceRows(locale, link.query!, defaultFonts).some((row) => row.label === link.label),
      ).toBe(true)
    expect(appearanceRows(locale, 'GitHub Dark', defaultFonts).map((row) => row.field)).toEqual(['dark'])
    expect(
      appearanceRows(locale, '12.5 px', { ...defaultFonts, codeFontSize: 12.5 }).map((row) => row.field),
    ).toEqual(['codeFontSize'])
  }
})

test('individual font edits share shortcut state and a failed write leaves the current sizes intact', () => {
  const db = storage()
  const before = { ...desktopFonts }
  try {
    setDesktopFontSize('uiFontSize', 20, db)
    setDesktopFontSize('codeFontSize', 16, db)
    setDesktopFontSize('terminalFontSize', 11, db)
    expect(db.values.size).toBe(1)
    expect(storedFonts([...db.values.values()][0]!, defaultFonts)).toEqual({
      uiFontSize: 20,
      codeFontSize: 16,
      terminalFontSize: 11,
    })
    expect(() =>
      setDesktopFontSize('codeFontSize', 12, {
        setItem() {
          throw Error('full')
        },
      }),
    ).toThrow()
    expect(desktopFonts.codeFontSize).toBe(16)
  } finally {
    Object.assign(desktopFonts, before)
  }
  saveWorkspaceEdit('a', { accent: false }, db)
  expect(readWorkspaceOverrides('a', db)).toEqual({ accent: false })
  expect(readWorkspaceOverrides('b', db)).toEqual({})
})

test('terminal text follows matching code sizes across settings edits and persistence', () => {
  const db = storage()
  const before = { ...desktopFonts }
  try {
    Object.assign(desktopFonts, defaultFonts)
    setDesktopFontSize('codeFontSize', 16, db)
    expect(desktopFonts.terminalFontSize).toBe(16)
    setDesktopFontSize('terminalFontSize', 12, db)
    setDesktopFontSize('codeFontSize', 18, db)
    expect(desktopFonts.terminalFontSize).toBe(12)
    setDesktopFontSize('terminalFontSize', 18, db)
    Object.assign(desktopFonts, storedFonts([...db.values.values()][0]!, defaultFonts))
    setDesktopFontSize('codeFontSize', 14, db)
    expect(storedFonts([...db.values.values()][0]!, defaultFonts)).toEqual({
      uiFontSize: 14,
      codeFontSize: 14,
      terminalFontSize: 14,
    })
    expect(() => setDesktopFontSize('codeFontSize', 15, {
      setItem() { throw Error('full') },
    })).toThrow()
    expect(desktopFonts.codeFontSize).toBe(14)
    expect(desktopFonts.terminalFontSize).toBe(14)
  } finally {
    Object.assign(desktopFonts, before)
  }
})
