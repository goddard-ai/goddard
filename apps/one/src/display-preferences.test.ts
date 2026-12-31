import { expect, test } from 'bun:test'
import type { AgentSession, Project } from '@waku/client'
import { createAttentionNavigation } from './attention-navigation'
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
  taskReadDelaySeconds: 4,
  dormantAfterDays: 7,
  starredIdleBeforeUnseen: false,
  preferStarredWhenNothingUnread: true,
  enterSteers: false,
  pasteSubmitEnabled: false,
  pasteSubmitWords: 'bo',
  compactOnSend: false,
  keepScrollOnSend: false,
  showResponseTokenSpeed: false,
  threeFingerSwipeNavigation: false,
  sidebarShortcutTags: true,
  sidebarComposerDrafts: false,
  sidebarDraftPreviewColor: 'accent',
  employeeChatsInBossPanel: true,
  sidebarEmployeeGroups: true,
  sidebarGroupRelatedTasks: true,
  recentTranscriptLimit: 3,
  voiceInputDeviceUid: '',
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
  expect(() => saveDisplayPreference('a', 'language', 'english', 'ja', { setItem: unavailable })).toThrow(
    'unavailable',
  )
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
      expect(rows).toHaveLength(14)
      expect(rows[1]!.options.map((o) => o.value)).toEqual(['0', '1', '2', '3', '4', '5', '6'])
      for (const row of rows) {
        const link = links.find((l) => l.page === 'general' && l.label === row.label)
        expect(link?.query).toBeTruthy()
        expect(sidebarSettings(locale, link!.query!).map((result) => result.field)).toContain(row.field)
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
    kind: 'insert',
    value: 'Go',
    submit: true,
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
    const override = {
      command_id: 'workspace.latest_unseen',
      context: 'Workspace',
      operation,
      ...(operation === 'replace' ? { sequence: [['ctrl', 'j']] } : {}),
    }
    const bytes = new TextEncoder().encode(JSON.stringify({ schema_version: 1, overrides: [override] }))
    return nextUnreadShortcut(taskNavigationProfile(bytes.buffer))
  }
  expect(hint('replace')).toBe('⌃J')
  expect(hint('unbind')).toBeUndefined()
  expect(sidebarSettings('en', '⌃J', hint('replace')).map((row) => row.field)).toEqual([
    'starredIdleBeforeUnseen',
    'preferStarredWhenNothingUnread',
    'pasteSubmitEnabled',
  ])
  expect(sidebarSettings('en', 'send and navigate', hint('unbind'))[0]?.description).toEndWith(
    'Go to next unread completion',
  )
  expect(sidebarSettings('en', '⌘Enter')[0]?.field).toBe('enterSteers')
})

test('session duration menus preserve GPUI presets, imported values and explicit Never', () => {
  const { save, read } = fixture()
  const rows = sidebarSettings('en', '')
  const delay = rows.find((row) => row.field === 'taskReadDelaySeconds')!
  const dormant = rows.find((row) => row.field === 'dormantAfterDays')!
  expect(delay.options.map((option) => option.value)).toEqual(['0', '2', '4', '8', '15'])
  expect(dormant.options.map((option) => option.value)).toEqual(['1', '2', '3', '7', '14', '30', 'null'])
  expect(delay.formatValue?.('13')).toBe('13 seconds')
  expect(dormant.formatValue?.('21')).toBe('21 days')
  for (const option of delay.options) {
    save('taskReadDelaySeconds', option.value)
    expect(read().taskReadDelaySeconds).toBe(Number(option.value))
  }
  for (const option of dormant.options) {
    save('dormantAfterDays', option.value)
    expect(read().dormantAfterDays).toBe(option.value === 'null' ? null : Number(option.value))
  }
  expect(() => save('dormantAfterDays', '0')).toThrow()
  expect(() => save('taskReadDelaySeconds', 'true')).toThrow()
  expect(read('b')).toEqual({ ...base, locale: 'zh-CN' })
})

test('both starred project switches and dormancy change the next jump independently', () => {
  const { save, read } = fixture()
  const now = Math.floor(Date.now() / 1000)
  const tasks = [
    { id: 'normal', project_id: 'plain', created_at: now, status: 'idle' },
    { id: 'star', project_id: 'favorite', created_at: now - 2 * 86400, status: 'idle' },
  ] as AgentSession[]
  const projects = [{ id: 'favorite', starred: true }] as Project[]
  const next = () => createAttentionNavigation().next(tasks, projects, {}, null, read(), 'preview')
  expect(next()).toBe('star')
  save('preferStarredWhenNothingUnread', 'false')
  expect(next()).toBe('normal')
  save('preferStarredWhenNothingUnread', 'true')
  tasks[0]!.status = 'waiting'
  expect(next()).toBe('normal')
  save('starredIdleBeforeUnseen', 'true')
  expect(next()).toBe('star')
  save('dormantAfterDays', '1')
  expect(next()).toBe('normal')
  save('dormantAfterDays', 'null')
  expect(next()).toBe('star')
})

test('sidebar tags default on and disabling them stays local to the profile', () => {
  const { save, read } = fixture()
  save('sidebarShortcutTags', 'false')
  expect(read().sidebarShortcutTags).toBe(false)
  expect(read('b').sidebarShortcutTags).toBe(true)
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    expect(sidebarSettings(locale, '⌘1–⌘9').map((row) => row.field)).toEqual(['sidebarShortcutTags'])
  }
})

test('recent transcript options include an imported non-preset count in sorted order', () => {
  const { save, read } = fixture()
  const options = sidebarSettings('en', '', undefined, 43)[0]!.options
  expect(options.map((o) => Number(o.value))).toEqual([
    ...Array.from({ length: 21 }, (_, i) => i),
    43,
    50,
    100,
  ])
  expect(sidebarSettings('en', '')[0]!.options.length).toBe(23)
  for (const count of [0, 1, 17, 50, 100]) {
    save('recentTranscriptLimit', String(count))
    expect(read().recentTranscriptLimit).toBe(count)
  }
  for (const value of ['101', '-1', '', '03', 'false'])
    expect(() => save('recentTranscriptLimit', value)).toThrow()
  expect(read('b').recentTranscriptLimit).toBe(3)
})

test('three-finger navigation is opt-in per profile and can be disabled again', () => {
  const { save, read } = fixture()
  expect(read().threeFingerSwipeNavigation).toBe(false)
  save('threeFingerSwipeNavigation', 'true')
  expect(read().threeFingerSwipeNavigation).toBe(true)
  expect(read('b').threeFingerSwipeNavigation).toBe(false)
  save('threeFingerSwipeNavigation', 'false')
  expect(read().threeFingerSwipeNavigation).toBe(false)
})

test('microphone UIDs are profile scoped and an explicit default overrides imported hardware', () => {
  const { save, read, values } = fixture()
  save('voiceInputDeviceUid', 'USB:01')
  expect(read().voiceInputDeviceUid).toBe('USB:01')
  expect(read('b').voiceInputDeviceUid).toBe('')
  save('voiceInputDeviceUid', '')
  const imported = { ...base, voiceInputDeviceUid: 'USB:02' }
  const storage = { getItem: (key: string) => values.get(key) ?? null }
  expect(restoreDisplayPreferences('a', imported, 'en', storage).voiceInputDeviceUid).toBe('')
})
