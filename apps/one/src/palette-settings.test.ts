import { expect, test } from 'bun:test'
import { gitExperiments, listenerMode, listenerRows, matchesExperiment, reviewBranchCard, sessionExperiments } from './daemon-settings'
import { bossRows } from './boss-settings'
import { friendsExperiment } from './friend-settings'
import { desktopText } from './desktop-language'
import { paletteSettings, type PaletteSettings } from './palette-settings'
import { terminalSettingsRows } from './terminal-settings'

const access: PaletteSettings = {
  external: false,
  listener: 'off',
  debugBuild: false,
  friends: false,
  computerUse: false,
  integrations: false,
  sound: false,
  open() {},
}

test('settings pages and search results respect opt-ins and daemon ownership', () => {
  const hidden = paletteSettings('en', access, true)
  expect(hidden.find(row => row.page === 'archived')).toMatchObject({
    id: 'archived-settings', label: 'Archived chats', keywords: expect.stringContaining('unarchive'),
  })
  expect(hidden.some((row) => ['friends', 'computer', 'integrations', 'commands'].includes(row.page))).toBe(false)
  expect(hidden.some(row => row.label === 'Local by default')).toBe(true)
  expect(hidden.some(row => row.label === 'Microphone')).toBe(true)
  expect(hidden.some((row) => row.label === 'Expose managed daemon')).toBe(true)
  expect(hidden.some((row) => row.label === 'External daemon')).toBe(false)

  const external = paletteSettings(
    'en',
    {
      ...access,
      external: true,
      computerUse: true,
      integrations: true,
      friends: true,
      commands: true,
    },
    true,
  )
  expect(external.some(row => row.label === 'Local by default')).toBe(false)
  expect(external.some(row => row.label === 'Microphone')).toBe(true)
  expect(external.some((row) => row.label === 'Expose managed daemon')).toBe(false)
  expect(external.some((row) => row.label === 'External daemon')).toBe(true)
  expect(external.some((row) => row.page === 'integrations')).toBe(true)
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

test('daemon palette links follow listener confirmation and open matching settings controls', () => {
  const state = { settings: { enabled: true }, pending: false, uncertain: false }
  const links = (listener: PaletteSettings['listener']) =>
    paletteSettings('en', { ...access, listener }, true).filter(
      (row) => row.page === 'daemon' && row.query,
    )
  const active = listenerMode(state, true)
  const rows = links(active)
  for (const field of ['access', 'port', 'origins', 'details', 'url', 'token', 'qr'] as const) {
    const target = rows.find((row) => row.id === 'setting:daemon:' + field)
    expect(target).toBeDefined()
    expect(listenerRows(target!.query!, true, true)[field]).toBe(true)
  }
  for (const mode of [
    listenerMode(state, false),
    listenerMode({ ...state, pending: true }, true),
    listenerMode({ ...state, uncertain: true }, true),
  ]) {
    const labels = links(mode).map((row) => row.label)
    expect(labels).toContain('Port')
    for (const label of ['Connection details', 'WebSocket URL', 'Token', 'QR code'])
      expect(labels).not.toContain(label)
  }
  expect(links('off').some((row) => row.label === 'Port')).toBe(false)
  expect(links(null).some((row) => row.label === 'Expose managed daemon')).toBe(false)
})

test('Git settings appear only for worktree management, independently of Git panel', () => {
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    expect(paletteSettings(locale, access, false).some(row => row.page === 'git')).toBe(false)
    const row = paletteSettings(locale, { ...access, git: true }, false).find(row => row.page === 'git')
    expect(row?.label).toBe(desktopText(locale, 'settings.git'))
    expect(row?.keywords).toContain(desktopText(locale, 'settings.git_keywords'))
  }
})

test('GitHub browser palette entry uses the localized experiment title and respects acknowledgement', () => {
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    const title = desktopText(locale, 'experiments.github_browser_title')
    const entry = paletteSettings(locale, access, true).find(
      (row) => row.id === 'setting:experiments:githubBrowser',
    )
    expect(entry).toMatchObject({ page: 'experiments', label: title, query: title })
    expect(gitExperiments(title, false, locale)).toEqual([])
    expect(gitExperiments(title, true, locale)).toContain('githubBrowser')
  }
})

test('dictation links distinguish the local experiment from its General control', () => {
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    const title = desktopText(locale, 'settings.composer_dictation')
    const destinations = (options: PaletteSettings) => paletteSettings(locale, options, true)
      .filter(row => row.query === title).map(row => row.page)
    expect(destinations(access)).toEqual(['experiments'])
    expect(destinations({ ...access, dictationExperiment: true })).toEqual(['general', 'experiments'])
    expect(destinations({ ...access, external: true, dictationExperiment: true })).toEqual([])
  }
})

test('palette experiment links use the destination language and preserve the warning', () => {
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    const rows = paletteSettings(locale, access, true)
    const query = (key: string) => rows.find(row => row.id === 'setting:experiments:' + key)?.query
    const sessions = desktopText(locale, 'experiments.group_sessions')
    expect(sessionExperiments(sessions, true, locale)).toEqual(sessionExperiments('', true, locale))
    for (const field of sessionExperiments('', true, locale)) {
      const title = query(field)
      expect(title).toBeTruthy()
      expect(sessionExperiments(title!, true, locale)).toContain(field)
      expect(sessionExperiments(title!, false, locale)).toEqual([])
    }
    expect(query('subagents_enabled')).toBe(desktopText(locale, 'experiments.subagents_title'))
    expect(query('voiceBriefing')).toBe(desktopText(locale, 'experiments.voice_briefing_title'))
    expect(query('automations')).toBe(desktopText(locale, 'experiments.automations_title'))
    expect(query('friends')).toBe(friendsExperiment(locale).label)
    const branch = reviewBranchCard(locale)
    expect(query('reviewBranch')).toBe(branch.label)
    expect(matchesExperiment(branch.label, desktopText(locale, 'experiments.group_git'), branch, locale)).toBe(true)
  }
})

test('Boss palette links only target controls enabled in the settings page', () => {
  for (const boss of [false, true]) {
    for (const locale of ['en', 'ja', 'zh-CN'] as const) {
      const links = paletteSettings(locale, { ...access, boss }, true)
        .filter(row => row.page === 'boss' && row.query).map(row => row.query).sort()
      expect(links).toEqual(bossRows(locale, '', true, boss).map(row => row.label).sort())
    }
  }
})
