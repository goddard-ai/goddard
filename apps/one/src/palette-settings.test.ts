import { expect, test } from 'bun:test'
import { desktopText } from './desktop-language'
import { paletteSettings, type PaletteSettings } from './palette-settings'
import { terminalSettingsRows } from './terminal-settings'

const access: PaletteSettings = {
  external: false,
  listener: true,
  friends: false,
  computerUse: false,
  sound: false,
  open() {},
}

test('settings pages and search results respect opt-ins and daemon ownership', () => {
  const hidden = paletteSettings('en', access, true)
  expect(hidden.some((row) => ['friends', 'computer', 'commands'].includes(row.page))).toBe(false)
  expect(hidden.some((row) => row.label === 'Expose managed daemon')).toBe(true)
  expect(hidden.some((row) => row.label === 'External daemon')).toBe(false)

  const external = paletteSettings(
    'en',
    {
      ...access,
      external: true,
      computerUse: true,
      friends: true,
      commands() {},
    },
    true,
  )
  expect(external.some((row) => row.label === 'Expose managed daemon')).toBe(false)
  expect(external.some((row) => row.label === 'External daemon')).toBe(true)
  expect(external.some((row) => row.page === 'friends')).toBe(true)
  expect(external.some((row) => row.page === 'commands')).toBe(true)
  expect(external.some((row) => row.id === 'setting:computer:apps')).toBe(true)
  expect(external.some((row) => row.id === 'setting:computer:screenRecording')).toBe(false)
})

test('localized setting links prefill a query the destination can match', () => {
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    const pages = paletteSettings(locale, access, false)
    expect(pages.every((row) => row.query === undefined)).toBe(true)
    expect(pages.find((row) => row.page === 'general')?.label).toBe(
      desktopText(locale, 'settings.general'),
    )
    const rows = paletteSettings(locale, access, true).filter(
      (row) => row.page === 'terminal' && row.query,
    )
    expect(rows).toHaveLength(4)
    for (const row of rows)
      expect(
        terminalSettingsRows(locale, row.query!, 13).some((setting) => setting.label === row.label),
      ).toBe(true)
  }
})
