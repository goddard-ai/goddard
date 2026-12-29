import { proxy, useSnapshot } from 'onyxia/valtio'
import type { TerminalTheme } from '../terminal/palette'
import { desktopText, type DesktopLocale } from './desktop-language'
import { draftColors, languageChoices } from './display-preferences'
import { fontPresets, type FontSizes } from './desktop-font'

// ThemeName::LIGHT and DARK order in crates/waku-protocol/src/theme.rs.
const palettes = {
  light: {
    github_light: 'GitHub Light',
    gruvbox_light_hard: 'Gruvbox Light Hard',
    rose_pine_dawn: 'Rosé Pine Dawn',
    everforest_light: 'Everforest Light',
    kanagawa_light: 'Kanagawa Light',
    kanso_pearl: 'Kansō Pearl',
    warm_burnout_light: 'Warm Burnout Light',
  },
  dark: {
    dracula_dark: 'Dracula',
    github_dark: 'GitHub Dark',
    gruvbox_dark: 'Gruvbox Dark',
    rose_pine_moon: 'Rosé Pine Moon',
    everforest_dark: 'Everforest Dark',
    zenburn_dark: 'Zenburn',
    poimandres_dark: 'Poimandres',
    kanso_zen: 'Kansō Zen',
    warm_burnout_dark: 'Warm Burnout Dark',
  },
}
type Slot = keyof TerminalTheme
const modes = ['system', 'light', 'dark'] as const
function valid(slot: Slot, value: string) {
  return slot === 'mode'
    ? modes.some((mode) => mode === value)
    : value === slot || Object.hasOwn(palettes[slot], value)
}
function key(owner: string, slot: Slot) {
  return JSON.stringify(['goddard.one.theme.v1', owner, slot])
}
export const desktopTheme = proxy<{ saved: TerminalTheme; preview: TerminalTheme | null }>({
  saved: { mode: 'system', light: 'light', dark: 'dark' },
  preview: null,
})

export function useDesktopTheme() {
  const theme = useSnapshot(desktopTheme)
  return theme.preview ?? theme.saved
}

export function restoreTheme(owner: string, base: TerminalTheme, storage: Pick<Storage, 'getItem'>) {
  const saved: TerminalTheme = { mode: 'system', light: 'light', dark: 'dark' }
  for (const slot of ['mode', 'light', 'dark'] as const) {
    if (valid(slot, base[slot])) Object.assign(saved, { [slot]: base[slot] })
    try {
      const value = storage.getItem(key(owner, slot))
      if (value && valid(slot, value)) Object.assign(saved, { [slot]: value })
    } catch {}
  }
  desktopTheme.saved = saved
  desktopTheme.preview = null
}

export function previewTheme(slot: Slot, value: string) {
  if (!valid(slot, value)) return
  desktopTheme.preview = {
    ...desktopTheme.saved,
    ...(slot === 'mode' ? {} : { mode: slot }),
    [slot]: value,
  }
}
export function saveTheme(owner: string, slot: Slot, value: string, storage: Pick<Storage, 'setItem'>) {
  desktopTheme.preview = null
  if (!valid(slot, value)) throw new Error('Unknown theme')
  storage.setItem(key(owner, slot), value)
  desktopTheme.saved = { ...desktopTheme.saved, [slot]: value }
}

export const appearanceTitles = {
  mode: 'settings.appearance',
  light: 'settings.light_theme',
  dark: 'settings.dark_theme',
  accent: 'settings.local_workspace_accent',
  sidebarDraftPreviewColor: 'settings.sidebar_draft_preview_color',
  language: 'language.title',
  uiFontFamily: 'settings.ui_font',
  codeFontFamily: 'settings.code_font',
  uiFontSize: 'settings.ui_font_size',
  codeFontSize: 'settings.code_font_size',
  terminalFontSize: 'settings.terminal_font_size',
  guidedReading: 'settings.guided_reading_title',
  compactOnSend: 'settings.transcript_prompt_position',
  showResponseTokenSpeed: 'settings.show_response_token_speed',
  markdown: 'settings.markdown_files',
} as const

export type AppearanceField = keyof typeof appearanceTitles
export function appearanceRows(
  locale: DesktopLocale,
  query: string,
  fonts: FontSizes,
  sidebarDrafts = false,
) {
  const t = (key: Parameters<typeof desktopText>[1]) => desktopText(locale, key)
  const option = (value: string, label: string) => ({ value, label })
  function row(
    field: AppearanceField,
    description: Parameters<typeof desktopText>[1],
    icon:
      | 'appearance'
      | 'sun'
      | 'moon'
      | 'size'
      | 'terminal'
      | 'languages'
      | 'type'
      | 'file'
      | 'gauge'
      | 'book'
      | 'pin',
    options: { value: string; label: string }[] = [],
  ) {
    const transcript =
      field === 'guidedReading' || field === 'compactOnSend' || field === 'markdown' || field === 'showResponseTokenSpeed'
    return {
      field,
      label: t(appearanceTitles[field]),
      description: t(description),
      icon,
      options,
      transcript,
    }
  }
  function slotOptions(slot: 'light' | 'dark') {
    return [
      option(slot, t(`settings.theme_${slot}`)),
      ...Object.entries(palettes[slot]).map(([value, label]) => option(value, label)),
    ]
  }
  function sizes(size: number) {
    return [...new Set([...fontPresets, size])]
      .sort((a, b) => a - b)
      .map((size) => option(String(size), size + ' px'))
  }
  const rows = [
    row(
      'mode',
      'settings.appearance_mode_description',
      'appearance',
      modes.map((mode) => option(mode, t(`settings.theme_${mode}`))),
    ),
    row('light', 'settings.light_theme_description', 'sun', slotOptions('light')),
    row('dark', 'settings.dark_theme_description', 'moon', slotOptions('dark')),
    row('accent', 'settings.local_workspace_accent_description', 'appearance'),
    ...(sidebarDrafts
      ? [
          row(
            'sidebarDraftPreviewColor',
            'settings.sidebar_draft_preview_color_description',
            'appearance',
            draftColors.map((color) =>
              option(color, t(`settings.sidebar_draft_preview_color_${color}`)),
            ),
          ),
        ]
      : []),
    row('language', 'language.description', 'languages', languageChoices(locale)),
    row('uiFontFamily', 'settings.ui_font_description', 'type'),
    row('codeFontFamily', 'settings.code_font_description', 'type'),
    row('uiFontSize', 'settings.ui_font_size_description', 'size', sizes(fonts.uiFontSize)),
    row('codeFontSize', 'settings.code_font_size_description', 'size', sizes(fonts.codeFontSize)),
    row(
      'terminalFontSize',
      'settings.terminal_font_size_description',
      'terminal',
      sizes(fonts.terminalFontSize),
    ),
    row('guidedReading', 'settings.guided_reading_description', 'book'),
    row('compactOnSend', 'settings.transcript_prompt_position_description', 'pin', [
      option('false', t('settings.transcript_prompt_position_top')),
      option('true', t('settings.transcript_prompt_position_compact')),
    ]),
    row('showResponseTokenSpeed', 'settings.show_response_token_speed_description', 'gauge'),
    row('markdown', 'settings.markdown_files_description', 'file', [
      option('true', t('settings.markdown_files_preview')),
      option('false', t('settings.markdown_files_source')),
    ]),
  ]
  const terms = query.trim().toLowerCase().split(/\s+/)
  const page = t('settings.appearance').toLowerCase()
  const group = t('settings.group_transcript')
  return rows.filter(({ transcript, label, description, options }) => {
    const text = [page, transcript ? group : '', label, description, ...options.map((o) => o.label)]
      .join(' ')
      .toLowerCase()
    return terms.every((term) => text.includes(term))
  })
}
