import { generalGitCards } from './general-git-settings'
import { expect, test } from 'bun:test'
import { gitPanelEnabled, readGitOverrides, saveGitOverride } from './git-experiments'
import type { WakuClient } from '@waku/client'
import {
  buildLabel,
  debugBuildRows,
  daemonSections,
  daemonResults,
  daemonSwitch,
  reviewBranchCard,
  reviewBranchWriter,
  experimentsAcknowledged,
  sessionExperiments,
  gitExperiments,
  listenerRows,
} from './daemon-settings'

test('daemon search filters the available cards and respects external ownership', () => {
  expect(daemonSections('daemon', true)).toEqual({
    hosts: true,
    external: true,
    awake: true,
  })
  expect(daemonSections('browser origins', false).external).toBe(false)
  expect(daemonSections('SSH', true)).toEqual({
    hosts: true,
    external: false,
    awake: false,
  })
  expect(listenerRows('browser origins', true, true).origins).toBe(true)
  expect(daemonSections('keep awake', false).awake).toBe(true)
})

test('Keep awake reads the latest document before changing just that field', async () => {
  const calls: unknown[] = []
  const client = {
    request: async (command: { type: string }) => {
      calls.push(command)
      return command.type === 'getSettings'
        ? { type: 'settings', settings: { keep_awake: false, qa_branch: 'custom', future: true } }
        : { type: 'ack' }
    },
  } as unknown as WakuClient
  expect(await daemonSwitch('keep_awake', client, false)).toBe(false)
  expect(await daemonSwitch('keep_awake', client, true)).toBe(true)
  expect(calls).toEqual([
    { type: 'getSettings' },
    { type: 'getSettings' },
    { type: 'updateSettings', settings: { keep_awake: true, qa_branch: 'custom', future: true } },
  ])
})

test('a retired settings page never writes and a missing acknowledgement is not success', async () => {
  const writes: string[] = []
  const client = {
    request: async ({ type }: { type: string }) => {
      writes.push(type)
      return { type: 'settings', settings: { keep_awake: false } }
    },
  } as unknown as WakuClient
  await expect(daemonSwitch('keep_awake', client, true, () => false)).rejects.toThrow()
  expect(writes).toEqual(['getSettings'])
  await expect(daemonSwitch('keep_awake', client, true)).rejects.toThrow('Could not update')
})

test('debug build rows distinguish app and daemon revisions and disappear in release', () => {
  const app = buildLabel('1.2.3', 'abc')
  expect(app).toBe('1.2.3 · abc')
  expect(debugBuildRows('', null, '2.0')).toEqual([])
  expect(debugBuildRows('daemon', app, buildLabel('2.0', null))).toEqual([
    { name: 'Daemon', value: '2.0' },
  ])
  expect(debugBuildRows('build', app, null)[1]?.value).toBe('Disconnected')
  expect(debugBuildRows('unrelated', app, null)).toEqual([])
})

test('listener search counts only rendered rows and inherits daemon keywords', () => {
  const hits = (query: string, enabled = true, confirmed = true) =>
    Object.entries(listenerRows(query, enabled, confirmed))
      .filter(([, show]) => show)
      .map(([key]) => key)
  expect(hits('QR code')).toEqual(['qr'])
  expect(hits('daemon QR')).toEqual(['qr'])
  expect(hits('QR', false)).toEqual([])
  expect(hits('QR', true, false)).toEqual([])
  expect(hits('interfaces')).toEqual(['port'])
  expect(hits('local hostname')).toEqual(['details'])
  expect(hits('port')).toEqual(hits(''))
})

test('search cannot bypass the experiments warning and only explicit acknowledgements unlock it', () => {
  expect(experimentsAcknowledged(null, { experiments_warning_acknowledged: 'true' })).toBe(false)
  expect(experimentsAcknowledged(null, { experiments_warning_acknowledged: true })).toBe(true)
  expect(experimentsAcknowledged('1', undefined)).toBe(true)
  expect(sessionExperiments('', false)).toEqual([])
  expect(sessionExperiments('Experiments', false)).toEqual([])
  expect(sessionExperiments('composer drafts', false)).toEqual([])
  expect(sessionExperiments('subagents', false)).toEqual([])
  expect(sessionExperiments('Sessions Attachments', true)).toEqual(['composer_drafts_experiment_enabled'])
  expect(sessionExperiments('composer drafts', true)).toEqual(['composer_drafts_experiment_enabled'])
  expect(sessionExperiments('agents routing', true)).toEqual(['subagents_enabled'])
  expect(sessionExperiments('websocket', true)).toEqual([])
  expect(sessionExperiments('wireframes', false)).toEqual([])
  expect(sessionExperiments('wireframes', true)).toEqual(['wireframes_experiment_enabled'])
  expect(sessionExperiments('computer use', false)).toEqual([])
  expect(sessionExperiments('computer use', true)).toEqual(['computer_use_experiment_enabled'])
  expect(sessionExperiments('', true)).toEqual(['subagents_enabled', 'boss_experiment_enabled', 'counsel_experiment_enabled', 'computer_use_experiment_enabled', 'integrations_enabled', 'wireframes_experiment_enabled', 'composer_drafts_experiment_enabled'])
})

test('the composer drafts switch preserves unrelated settings and skips redundant writes', async () => {
  const writes: unknown[] = []
  const settings = { keep_awake: true, composer_drafts_experiment_enabled: false, future: 3 }
  const client = {
    request: async (command: { type: string }) => {
      if (command.type === 'getSettings') return { type: 'settings', settings }
      writes.push(command)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const field = 'composer_drafts_experiment_enabled'
  expect(await daemonSwitch(field, client, false)).toBe(false)
  expect(await daemonSwitch(field, client, true)).toBe(true)
  expect(writes).toEqual([{ type: 'updateSettings', settings: { ...settings, [field]: true } }])
})

test('GitHub switches respect the experiments warning, group and individual search terms', () => {
  expect(gitExperiments('GitHub', false)).toEqual([])
  expect(gitExperiments('Git & review', true)).toEqual([
    'gitPanel', 'worktreeManagement', 'githubReferences', 'sidebarPullRequests', 'githubBrowser', 'githubInbox', 'githubActivity', 'projectsPage', 'reviewQueue',
  ])
  expect(gitExperiments('GitHub inbox', true)).toEqual(['githubInbox'])
  expect(gitExperiments('review comments', true)).toEqual(['sidebarPullRequests'])
  expect(gitExperiments('agent prompts', true)).toEqual(['githubReferences'])
})

test('GitHub overrides follow the desktop profile and only replace explicit preferences', () => {
  const values = new Map<string, string>()
  const storage = {
    setItem(key: string, value: string) { values.set(key, value) },
    getItem(key: string) { return values.get(key) ?? null },
  }
  saveGitOverride('local', 'githubReferences', false, storage)
  saveGitOverride('local', 'githubInbox', true, storage)
  saveGitOverride('local', 'githubBrowser', false, storage)
  saveGitOverride('other', 'sidebarPullRequests', false, storage)
  expect(readGitOverrides('other', storage)).toEqual({ sidebarPullRequests: false })
  const legacy = { githubReferences: true, sidebarPullRequests: true, githubBrowser: true, githubInbox: false }
  expect({ ...legacy, ...readGitOverrides('local', storage) }).toEqual({
    githubReferences: false, sidebarPullRequests: true, githubBrowser: false, githubInbox: true,
  })
})

test('Git panel follows the GPUI build default until explicitly changed for the profile', () => {
  expect(gitPanelEnabled(undefined, false)).toBe(false)
  expect(gitPanelEnabled(undefined, true)).toBe(true)
  expect(gitPanelEnabled(false, true)).toBe(false)
  expect(gitPanelEnabled(true, false)).toBe(true)
  expect(gitExperiments('commit graph', false)).toEqual([])
  expect(gitExperiments('commit graph', true)).toEqual(['gitPanel'])
  const values = new Map<string, string>()
  saveGitOverride('local', 'gitPanel', false, { setItem: (key, value) => values.set(key, value) })
  const storage = { getItem: (key: string) => values.get(key) ?? null }
  expect(readGitOverrides('local', storage)).toEqual({ gitPanel: false })
  expect(readGitOverrides('other', storage)).toEqual({})
})

test('General Git controls preserve GPUI choice order and save only explicit per-owner overrides', () => {
  const values = new Map<string,string>()
  const storage = { getItem: (key:string) => values.get(key) ?? null, setItem: (key:string, value:string) => values.set(key,value) }
  const controls = generalGitCards('en','')
  expect(controls.map(card=>card.field)).toEqual(['syncWithMerge','autoFetchRemotes','autoResolveInChat','autoResolveLandConflicts','autoCommitReminderOnLand'])
  expect(controls[0]?.options).toEqual(['Rebase','Merge'])
  expect(generalGitCards('en','git automatically').map(card=>card.field)).toEqual(['autoFetchRemotes'])
  expect(generalGitCards('ja','同期方法')[0]?.field).toBe('syncWithMerge')
  saveGitOverride('desktop','autoFetchRemotes',false,storage)
  saveGitOverride('desktop','syncWithMerge',true,storage)
  expect(readGitOverrides('desktop',storage)).toEqual({autoFetchRemotes:false,syncWithMerge:true})
  expect(readGitOverrides('other',storage)).toEqual({})
})

test('daemon results rank each available control once, including mixed page and direct terms', () => {
  const [direct, inherited] = daemonResults('remote port', false, 'active', [])
  expect(direct?.source).toBe('setting')
  expect(direct?.rows.port).toBe(true)
  expect(direct?.sections.hosts).toBe(true)
  expect(inherited?.source).toBe('page')
  expect(inherited?.rows.origins).toBe(true)
  for (const field of Object.keys(direct!.rows) as Array<keyof typeof direct.rows>) {
    expect(direct!.rows[field]).not.toBe(inherited!.rows[field])
  }
  expect(daemonResults('daemon QR', false, 'active', [])).toHaveLength(1)
  expect(daemonResults('daemon QR', false, 'unconfirmed', []).some((group) => group.visible)).toBe(
    false,
  )
})

test('daemon keeps one stable host editor while its search rank and visibility change', () => {
  for (const query of ['', 'remote', 'token', 'SSH', 'QR', 'no matches']) {
    const groups = daemonResults(query, false, 'active', [])
    expect(groups.filter((group) => group.hostEditor).map((group) => group.key)).toEqual(['daemon'])
    expect(new Set(groups.map((group) => group.key)).size).toBe(groups.length)
    expect(groups.every((group) => !group.sections.hosts || group.hostEditor)).toBe(true)
    expect(groups.some((group) => group.visible)).toBe(query !== 'no matches')
  }
})

test('daemon search respects listener ownership, confirmation and debug build availability', () => {
  const active = daemonResults('token', false, 'active', [])
  expect(active.map((group) => group.rows.token)).toEqual([true, false])
  expect(active.map((group) => group.rows.qr)).toEqual([false, true])
  for (const mode of ['off', 'unconfirmed', null] as const) {
    const groups = daemonResults('token', mode === null, mode, [])
    expect(groups.some((group) => group.rows.token || group.rows.qr)).toBe(false)
    expect(groups[0]?.sections.external).toBe(mode === null)
  }
  const builds = debugBuildRows('daemon', 'v1', 'v2')
  const groups = daemonResults('daemon', true, null, builds)
  expect(groups.flatMap((group) => group.builds)).toEqual([{ name: 'Daemon', value: 'v2' }])
})

test('Projects page access is independent of GitHub browsing and worktree management', () => {
  const values = new Map<string, string>()
  const storage = {
    setItem(key: string, value: string) { values.set(key, value) },
    getItem(key: string) { return values.get(key) ?? null },
  }
  saveGitOverride('desktop', 'projectsPage', true, storage)
  saveGitOverride('desktop', 'githubBrowser', false, storage)
  expect(readGitOverrides('desktop', storage)).toEqual({ projectsPage: true, githubBrowser: false })
  saveGitOverride('desktop', 'projectsPage', false, storage)
  saveGitOverride('desktop', 'githubBrowser', true, storage)
  expect(readGitOverrides('desktop', storage)).toEqual({ projectsPage: false, githubBrowser: true })
  expect(readGitOverrides('other', storage)).toEqual({})
})

test('review branch hints follow the daemon default across locales', () => {
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    expect(reviewBranchCard(locale).description).toContain('dev')
    expect(reviewBranchCard(locale).placeholder).toBe('dev')
  }
})

test('review branch edits coalesce while saving and preserve intervening settings', async () => {
  const writes: unknown[] = []
  let save!: ReturnType<typeof reviewBranchWriter>
  save = reviewBranchWriter({
    async request(command: { type: string; settings?: unknown }) {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { qa_branch: 'dev', future: writes.length } }
      writes.push(command.settings)
      if (writes.length === 1) {
        void save('qa/n')
        void save(' qa/next ')
      }
      return { type: 'ack' }
    },
  } as unknown as WakuClient)
  expect(await save('qa')).toBe('qa/next')
  expect(writes).toEqual([{ qa_branch: 'qa', future: 0 }, { qa_branch: 'qa/next', future: 1 }])
})

test('review branch writer can retry a failed clear and skips unchanged writes', async () => {
  let writes = 0
  const save = reviewBranchWriter({
    async request(command: { type: string }) {
      if (command.type === 'getSettings') return { type: 'settings', settings: { qa_branch: 'dev' } }
      return { type: ++writes === 1 ? 'error' : 'ack' }
    },
  } as unknown as WakuClient)
  expect(await save(' dev ')).toBe('dev')
  await expect(save('')).rejects.toThrow()
  expect(await save('  ')).toBe('')
  expect(writes).toBe(2)
})
