import { expect, test } from 'bun:test'
import {
  legacyTerminalPreferences,
  readTerminalPreferences,
  saveTerminalPreference,
  terminalPreferences,
  terminalSettingsRows,
} from './terminal-settings'

test('legacy terminal preferences honor platform aliases and default to links and selection copying', () => {
  const base = { modifier: 'cmd_or_ctrl' as const, openInMouseMode: true, copyOnSelect: true }
  expect(legacyTerminalPreferences({})).toEqual(base)
  for (const modifier of ['cmd', 'ctrl', 'cmd_or_ctrl'])
    expect(legacyTerminalPreferences({ terminal_link_modifier: modifier })).toEqual(base)
  expect(
    legacyTerminalPreferences({
      terminal_link_modifier: 'alt',
      terminal_copy_on_select: false,
      terminal_open_links_in_mouse_mode: false,
    }),
  ).toEqual({ modifier: 'alt', copyOnSelect: false, openInMouseMode: false })
})

test('changes reach open panes only after a successful write and stay scoped to the desktop', () => {
  const values = new Map<string, string>()
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value)
    },
  }
  const base = legacyTerminalPreferences({})
  const previous = { ...terminalPreferences }
  try {
    saveTerminalPreference('a', { field: 'modifier', value: 'alt' }, storage)
    saveTerminalPreference('a', { field: 'copyOnSelect', value: false }, storage)
    expect(terminalPreferences.modifier).toBe('alt')
    expect(terminalPreferences.copyOnSelect).toBe(false)
    expect(readTerminalPreferences('a', base, storage)).toEqual({
      ...base,
      modifier: 'alt',
      copyOnSelect: false,
    })
    expect(readTerminalPreferences('b', base, storage)).toEqual(base)
    expect(() =>
      saveTerminalPreference(
        'a',
        { field: 'modifier', value: 'cmd_or_ctrl' },
        {
          setItem() {
            throw Error('storage unavailable')
          },
        },
      ),
    ).toThrow()
    expect(terminalPreferences.modifier).toBe('alt')
  } finally {
    Object.assign(terminalPreferences, previous)
  }
})

test('terminal search and presets include the imported size, translated click text and selector labels', () => {
  const rows = terminalSettingsRows('en', '', 13.5)
  expect(rows.map((row) => row.field)).toEqual([
    'font',
    'openInMouseMode',
    'modifier',
    'copyOnSelect',
  ])
  expect(rows[0]?.options.map((item) => item.label)).toEqual([
    '11 px',
    '12 px',
    '13 px',
    '13.5 px',
    '14 px',
    '15 px',
    '16 px',
    '18 px',
    '20 px',
  ])
  expect(rows[1]?.label).toContain('⌘')
  expect(terminalSettingsRows('en', 'vim', 13).map((row) => row.field)).toEqual(['openInMouseMode'])
  expect(terminalSettingsRows('en', 'shell', 13)).toHaveLength(4)
  for (const locale of ['ja', 'zh-CN'] as const)
    expect(terminalSettingsRows(locale, '', 13)[1]?.description).not.toContain('%{')
})
