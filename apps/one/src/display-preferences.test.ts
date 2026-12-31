import { expect, test } from 'bun:test'
import { composerPasteEdit } from './composer-paste'
import { composerSubmitAction } from './composer-list'
import { nextUnreadShortcut, taskNavigationProfile } from './task-navigation-shortcuts'
import { appearanceRows } from './appearance-settings'
import { defaultFonts } from './desktop-font'
import {
  restoreDisplayPreferences,
  saveDisplayPreference,
  sidebarSettings,
  type DisplayPreferences,
} from './display-preferences'
import { paletteSettings } from './palette-settings'

const base: DisplayPreferences = {
  language: 'system',
  enterSteers: false,
  pasteSubmitEnabled: false,
  pasteSubmitWords: 'bo',
  compactOnSend: false,
  keepScrollOnSend: false,
  showResponseTokenSpeed: false,
  sidebarComposerDrafts: false,
  sidebarDraftPreviewColor: 'accent',
  employeeChatsInBossPanel: true,
  sidebarEmployeeGroups: true,
  sidebarGroupRelatedTasks: true,
  sidebarDayStartHour: 4,
}
function fixture() {
  const values = new Map<string, string>()
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value)
    },
  }
  return {
    values,
    save: (field: keyof DisplayPreferences, value: string) =>
      saveDisplayPreference('a', field, value, 'ja-JP', storage),
    read: (owner = 'a') => restoreDisplayPreferences(owner, base, 'zh-Hans', storage),
  }
}

test('explicit language stays fixed across system changes and System follows the current locale', () => {
  const { save, read } = fixture()
  expect(save('language', 'japanese')).toEqual({ language: 'japanese', locale: 'ja' })
  expect(read().locale).toBe('ja')
  expect(read('b')).toEqual({ ...base, locale: 'zh-CN' })
  expect(save('language', 'simplified-chinese')).toMatchObject({ locale: 'zh-CN' })
  expect(save('language', 'english')).toMatchObject({ locale: 'en' })
  expect(save('language', 'system')).toMatchObject({ locale: 'ja' })
  expect(read().locale).toBe('zh-CN')
})

test('hidden preview colors and explicit false values survive independently of damaged settings', () => {
  const { save, read, values } = fixture()
  save('employeeChatsInBossPanel', 'false')
  save('sidebarEmployeeGroups', 'false')
  save('sidebarGroupRelatedTasks', 'false')
  save('sidebarComposerDrafts', 'true')
  save('sidebarDraftPreviewColor', 'loud')
  save('sidebarComposerDrafts', 'false')
  for (let i = 0; i <= 6; i++) {
    save('sidebarDayStartHour', String(i))
    expect(read().sidebarDayStartHour).toBe(i)
  }
  for (const invalid of ['7', '-1', '01', '1.5', ''])
    expect(() => save('sidebarDayStartHour', invalid)).toThrow()
  expect(() => save('sidebarDraftPreviewColor', 'invalid')).toThrow()
  expect(() => save('sidebarComposerDrafts', '0')).toThrow()
  expect(() => save('language', 'ja')).toThrow()
  expect(read().sidebarDayStartHour).toBe(6)
  for (const [key, value] of values) if (value === '6') values.set(key, 'broken')
  expect(read()).toEqual({
    ...base,
    locale: 'zh-CN',
    employeeChatsInBossPanel: false,
    sidebarEmployeeGroups: false,
    sidebarGroupRelatedTasks: false,
    sidebarDraftPreviewColor: 'loud',
  })
  expect(read('b')).toEqual({ ...base, locale: 'zh-CN' })
})

test('unavailable storage falls back to imported values and surfaces failed saves', () => {
  const unavailable = () => {
    throw new Error('unavailable')
  }
  expect(restoreDisplayPreferences('a', base, 'ja', { getItem: unavailable })).toEqual({
    ...base,
    locale: 'ja',
  })
  expect(() =>
    saveDisplayPreference('a', 'language', 'english', 'ja', { setItem: unavailable }),
  ).toThrow('unavailable')
})

test('localized palette links reach sidebar and language rows, with draft color gated by previews', () => {
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    for (const sidebarDrafts of [true, false]) {
      const links = paletteSettings(
        locale,
        {
          external: false,
          listener: null,
          debugBuild: false,
          friends: false,
          computerUse: false,
          integrations: false,
          sound: false,
          open() {},
          sidebarDrafts,
        },
        true,
      )
      const rows = sidebarSettings(locale, '')
      expect(rows).toHaveLength(7)
      expect(rows[0]!.options.map((o) => o.value)).toEqual(['0', '1', '2', '3', '4', '5', '6'])
      for (const row of rows) {
        const link = links.find((l) => l.page === 'general' && l.label === row.label)
        expect(link?.query).toBeTruthy()
        expect(sidebarSettings(locale, link!.query!)).toContainEqual(row)
      }
      const appearance = appearanceRows(locale, '', defaultFonts, true)
      for (const row of appearance.filter(
        (r) => r.field === 'language' || r.field === 'sidebarDraftPreviewColor',
      )) {
        const visible = row.field === 'language' || sidebarDrafts
        const link = links.find((l) => l.page === 'appearance' && l.label === row.label)
        expect(!!link?.query).toBe(visible)
        for (const option of row.options) {
          expect(
            appearanceRows(locale, option.label, defaultFonts, sidebarDrafts).some(
              (r) => r.field === row.field,
            ),
          ).toBe(visible)
        }
      }
    }
  }
})

test('the response speed override preserves both opt-in and opt-out per profile', () => {
  const { save, read } = fixture()
  expect(read().showResponseTokenSpeed).toBe(false)
  save('showResponseTokenSpeed', 'true')
  expect(read().showResponseTokenSpeed).toBe(true)
  expect(read('b').showResponseTokenSpeed).toBe(false)
  save('showResponseTokenSpeed', 'false')
  expect(read().showResponseTokenSpeed).toBe(false)
})

test('send positioning and keep-scroll preferences can be changed independently', () => {
  const { read, save } = fixture()
  save('compactOnSend', 'true')
  expect(read()).toMatchObject({ compactOnSend: true, keepScrollOnSend: false })
  save('keepScrollOnSend', 'true')
  save('compactOnSend', 'false')
  expect(read()).toMatchObject({ compactOnSend: false, keepScrollOnSend: true })
  expect(read('b')).toMatchObject({ compactOnSend: false, keepScrollOnSend: false })
})

test('composer shortcuts survive reload and pausing paste keeps the configured phrases', () => {
  const { save, read } = fixture()
  const enter = { metaKey: false, ctrlKey: false }
  const draft = { text: 'keep going' }
  save('enterSteers', 'true')
  expect(composerSubmitAction(enter, read().enterSteers, draft)).toBe('steer')
  expect(composerSubmitAction({ ...enter, metaKey: true }, read().enterSteers, draft)).toBe('send')
  save('pasteSubmitWords', '  bo, send now  ')
  save('pasteSubmitEnabled', 'true')
  const field = { value: '', selectionStart: 0, selectionEnd: 0 }
  expect(composerPasteEdit('Go send now', read().pasteSubmitWords, field)).toMatchObject({
    kind: 'insert', value: 'Go', submit: true,
  })
  save('pasteSubmitEnabled', 'false')
  expect(read()).toMatchObject({ pasteSubmitWords: 'bo, send now', pasteSubmitEnabled: false })
  save('pasteSubmitEnabled', 'true')
  save('pasteSubmitWords', '  ')
  expect(composerPasteEdit('Go bo', read().pasteSubmitWords, field)).toEqual({ kind: 'native' })
  expect(read('b')).toEqual({ ...base, locale: 'zh-CN' })
})

test('session settings show the resolved unread shortcut and omit it when unbound', () => {
  expect(nextUnreadShortcut(taskNavigationProfile())).toBe('⌘D')
  function hint(operation: string) {
    const override = { command_id: 'workspace.latest_unseen', context: 'Workspace', operation,
      ...(operation === 'replace' ? { sequence: [['ctrl', 'j']] } : {}) }
    const bytes = new TextEncoder().encode(JSON.stringify({ schema_version: 1, overrides: [override] }))
    return nextUnreadShortcut(taskNavigationProfile(bytes.buffer))
  }
  expect(hint('replace')).toBe('⌃J')
  expect(hint('unbind')).toBeUndefined()
  expect(sidebarSettings('en', '⌃J', hint('replace'))[0]?.field).toBe('pasteSubmitEnabled')
  expect(sidebarSettings('en', 'send and navigate', hint('unbind'))[0]?.description)
    .toEndWith('Go to next unread completion')
  expect(sidebarSettings('en', '⌘Enter')[0]?.field).toBe('enterSteers')
})
