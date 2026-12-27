import { proxy } from 'onyxia/valtio'
import { desktopText, type DesktopLocale } from './desktop-language'
import { fontPresets } from './desktop-font'
import type { LinkPreferences } from '../terminal/links'

export type TerminalPreferences = LinkPreferences & { copyOnSelect: boolean }
export const terminalPreferences = proxy<TerminalPreferences>({
  copyOnSelect: true,
  modifier: 'cmd_or_ctrl',
  openInMouseMode: true,
})

export function legacyTerminalPreferences(value: {
  terminal_copy_on_select?: unknown
  terminal_link_modifier?: unknown
  terminal_open_links_in_mouse_mode?: unknown
}): TerminalPreferences {
  return {
    copyOnSelect: value.terminal_copy_on_select !== false,
    modifier: value.terminal_link_modifier === 'alt' ? 'alt' : 'cmd_or_ctrl',
    openInMouseMode: value.terminal_open_links_in_mouse_mode !== false,
  }
}

export type TerminalEdit =
  | { field: 'modifier'; value: LinkPreferences['modifier'] }
  | { field: 'copyOnSelect' | 'openInMouseMode'; value: boolean }
  | { field: 'font'; value: number }
function key(owner: string, field: string) {
  return JSON.stringify(['goddard.one.terminal-settings.v1', owner, field])
}
export function readTerminalPreferences(
  owner: string,
  base: TerminalPreferences,
  storage: Pick<Storage, 'getItem'>,
) {
  const next = { ...base }
  for (const field of ['copyOnSelect', 'openInMouseMode', 'modifier'] as const) {
    try {
      const value = storage.getItem(key(owner, field))
      if (field === 'modifier') {
        if (value === 'alt' || value === 'cmd_or_ctrl') next[field] = value
      } else if (value === 'true' || value === 'false') next[field] = value === 'true'
    } catch {}
  }
  return next
}

export function saveTerminalPreference(
  owner: string,
  edit: Exclude<TerminalEdit, { field: 'font' }>,
  storage: Pick<Storage, 'setItem'>,
) {
  storage.setItem(key(owner, edit.field), String(edit.value))
  Object.assign(terminalPreferences, { [edit.field]: edit.value })
}

export function terminalSettingsRows(locale: DesktopLocale, query: string, size: number) {
  const title = desktopText(locale, 'settings.terminal')
  const terms = query.trim().toLowerCase().split(/\s+/)
  const sizes = fontPresets.includes(size)
    ? fontPresets
    : [...fontPresets, size].sort((a, b) => a - b)
  const rows = [
    {
      field: 'font',
      icon: 'M4 5l7 7-7 7m9 0h7',
      label: desktopText(locale, 'settings.terminal_font_size'),
      description: desktopText(locale, 'settings.terminal_font_size_description'),
      options: sizes.map((value) => ({ value: String(value), label: value + ' px' })),
    },
    {
      field: 'openInMouseMode',
      icon: 'M14 3h7v7M21 3 10 14m9-1v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2h6',
      label: desktopText(locale, 'settings.terminal_mouse_mode_click', { modifier: '⌘' }),
      description: desktopText(locale, 'settings.terminal_mouse_mode_click_description', {
        modifier: '⌘',
      }),
      options: [
        { value: 'true', label: desktopText(locale, 'settings.terminal_mouse_mode_click_links') },
        {
          value: 'false',
          label: desktopText(locale, 'settings.terminal_mouse_mode_click_program'),
        },
      ],
    },
    {
      field: 'modifier',
      icon: 'M9 9H6a3 3 0 1 1 3-3v12a3 3 0 1 1-3-3h12a3 3 0 1 1-3 3V6a3 3 0 1 1 3 3Z',
      label: desktopText(locale, 'settings.terminal_link_modifier'),
      description: desktopText(locale, 'settings.terminal_link_modifier_description'),
      options: [
        { value: 'cmd_or_ctrl', label: 'Command' },
        { value: 'alt', label: 'Option' },
      ],
    },
    {
      field: 'copyOnSelect',
      icon: 'M9 9h12v12H9zM5 15H3V3h12v2',
      label: desktopText(locale, 'settings.terminal_copy_on_select'),
      description: desktopText(locale, 'settings.terminal_copy_on_select_description'),
      options: [],
    },
  ] as const
  const matches = rows.filter((row) => {
    const text = [title, row.label, row.description, ...row.options.map((option) => option.label)]
      .join(' ')
      .toLowerCase()
    return terms.every((term) => text.includes(term))
  })
  const keywords = desktopText(locale, 'settings.terminal_keywords').toLowerCase()
  return !matches.length && terms.every((term) => keywords.includes(term)) ? rows : matches
}
