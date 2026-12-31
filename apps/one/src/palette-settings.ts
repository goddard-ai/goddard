import { computerRows, matchingComputerRows } from './computer-settings'
import {
  gitExperiments,
  reviewBranchCard,
  sessionExperiments,
  switchCard,
  type ListenerMode,
} from './daemon-settings'
import { desktopText, type DesktopLocale } from './desktop-language'
import { friendsExperiment } from './friend-settings'
import { gitCard } from './git-experiments'

import { sidebarTitles } from './display-preferences'
import { appearanceTitles } from './appearance-settings'

export type SettingsPage =
  'general' | 'boss' | 'appearance' | 'providers' | 'commands' | 'terminal' | 'git' | 'archived' | 'jev' | 'integrations' | 'computer' | 'friends' | 'daemon' | 'experiments'

export type SettingsVisit = { page: SettingsPage; query?: string; add?: boolean }

export type PaletteSettings = {
  computerUse: boolean
  integrations: boolean
  friends: boolean
  sound: boolean
  external: boolean
  listener: ListenerMode | null
  debugBuild: boolean
  open(visit: SettingsVisit): void
  commands?: boolean
  git?: boolean
  sidebarDrafts?: boolean
  boss?: boolean
  dictationExperiment?: boolean
}

type Setting = {
  id: string
  page: SettingsPage
  label: string
  keywords: string
  group?: string
  query?: string
}

const pages = [
  ['general', 'settings.general', 'settings preferences general local privacy updates'],
  ['boss', 'settings.boss', 'boss'],
  ['appearance', 'settings.appearance', 'settings preferences appearance theme fonts'],
  ['providers', 'settings.providers', 'settings preferences providers agents models cli'],
  [
    'commands',
    'settings.commands',
    'settings preferences custom commands terminal shell run script palette',
  ],
  [
    'terminal',
    'settings.terminal',
    'settings preferences terminal shell font size link modifier click copy select',
  ],
  ['git', 'settings.git', 'settings preferences git worktrees branches'],
  ['archived', 'settings.archived', 'settings preferences archived chats restore unarchive'],
  [
    'daemon',
    'settings.daemon',
    'settings preferences daemon server remote web network origin token port',
  ],
  [
    'computer',
    'settings.computer_use',
    'settings preferences computer use accessibility screen recording',
  ],
  [
    'jev',
    'settings.jev',
    'settings preferences jev typesafe eval evaluation model auto routing router backend',
  ],
  ['integrations', 'settings.integrations', 'settings preferences integrations mcp servers agents tools oauth'],
  [
    'experiments',
    'settings.experiments',
    'settings preferences experiments experimental beta opt in unfinished preview',
  ],
  [
    'friends',
    'command_palette.manage_friends',
    'friends requests transfers sharing sync manage settings',
  ],
] as const

// Use the same title as the destination's search field. Only include settings
// backed by a rendered control in One.
const titles = {
  boss: ['experiments.boss_title', 'boss.avatar_style', 'boss.employee_chats_in_panel', 'boss.employee_groups', 'experiments.employee_search_window'],
  appearance: Object.values(appearanceTitles),
  general: [
    'settings.local_by_default',
    'settings.default_workspace',
    ...Object.values(sidebarTitles),
    'settings.composer_dictation',
    'settings.new_worktree_base',
    'settings.sync_strategy',
    'settings.auto_fetch_remotes',
    'settings.sync_conflict_handling',
    'settings.land_conflict_handling',
    'settings.land_commit_reminder',
    'settings.finished_turn_notification',
    'settings.waiting_input_notification',
    'settings.completion_sound',
    'settings.new_worktree_sync_default_branch',
    'settings.microphone',
  ],
  terminal: [
    'settings.terminal_font_size',
    'settings.terminal_mouse_mode_click',
    'settings.terminal_link_modifier',
    'settings.terminal_copy_on_select',
  ],
  providers: ['providers.coding_agents', 'inference.providers'],
  jev: [
    'routing.backend',
    'routing.credential',
    'suggestions.move_fast_title',
    'auto_prompts.title',
  ],
} as const

export function paletteSettings(
  locale: DesktopLocale,
  access: PaletteSettings,
  searching: boolean,
) {
  const rows: Setting[] = []
  for (const [page, key, keywords] of pages) {
    if (
      (page === 'friends' && !access.friends) ||
      (page === 'integrations' && !access.integrations) ||
      (page === 'computer' && !access.computerUse) ||
      (page === 'git' && !access.git) ||
      (page === 'commands' && !access.commands)
    )
      continue
    const group = desktopText(locale, key)
    rows.push({ id: page + '-settings', page, label: group, keywords: page === 'appearance' ? desktopText(locale, 'settings.appearance_keywords')
      : page === 'experiments' ? keywords + ' ' + desktopText(locale, 'settings.experiments_keywords')
      : page === 'boss' ? desktopText(locale, 'settings.boss_keywords')
      : page === 'git' ? keywords + ' ' + desktopText(locale, 'settings.git_keywords')
      : page === 'commands' ? keywords + ' ' + desktopText(locale, 'settings.commands_keywords')
      : page === 'archived' ? desktopText(locale, 'settings.archived_keywords')
      : page === 'integrations' ? desktopText(locale, 'settings.integrations_keywords') : keywords })
    if (!searching) continue
    function setting(field: string, label: string) {
      rows.push({
        id: 'setting:' + page + ':' + field,
        page,
        label,
        group,
        query: label,
        keywords: label + ' settings preferences ' + group,
      })
    }
    if (page === 'boss' || page === 'appearance' || page === 'general' || page === 'terminal' || page === 'providers' || page === 'jev') {
      for (const field of titles[page]) {
        if (page === 'boss' && field !== 'experiments.boss_title' && !access.boss) continue
        if (field === 'settings.local_by_default' && access.external) continue
        if (field === 'settings.composer_dictation' && (access.external || !access.dictationExperiment)) continue
        if (field === appearanceTitles.sidebarDraftPreviewColor && !access.sidebarDrafts) continue
        setting(field, desktopText(locale, field, { modifier: '⌘' }))
      }
      if (page === 'general' && access.sound) {
        for (const field of [
          'settings.completion_sound_starred',
          'settings.completion_sound_name',
          'settings.completion_sound_volume',
        ] as const)
          setting(field, desktopText(locale, field))
      }
    } else if (page === 'daemon') {
      if (access.external) setting('external', 'External daemon')
      else if (access.listener) {
        setting('expose', 'Expose managed daemon')
        if (access.listener !== 'off') {
          setting('access', 'Listener access')
          setting('port', 'Port')
          setting('origins', 'Allowed browser origins')
        }
        if (access.listener === 'active') {
          setting('details', 'Connection details')
          setting('url', 'WebSocket URL')
          setting('token', 'Token')
          setting('qr', 'QR code')
        }
      }
      if (access.debugBuild) setting('build', 'Build')
      setting('hosts', 'Remote hosts')
      setting('awake', switchCard('keep_awake', locale).label)
    } else if (page === 'computer') {
      const available = matchingComputerRows('', !access.external)
      for (const field of Object.keys(available) as (keyof typeof available)[])
        if (available[field]) setting(field, computerRows[field].title)
    } else if (page === 'experiments') {
      // The destination checks the saved warning acknowledgement before
      // applying any filter. This list never changes the experiment itself.
      for (const field of sessionExperiments('', true, locale)) {
        setting(field, switchCard(field, locale).label)
        if (field === 'subagents_enabled') setting('automations', desktopText(locale, 'experiments.automations_title'))
        if (field === 'wireframes_experiment_enabled' && !access.external)
          setting('settings.composer_dictation', desktopText(locale, 'settings.composer_dictation'))
      }
      setting('voiceBriefing', desktopText(locale, 'experiments.voice_briefing_title'))
      for (const field of gitExperiments('', true, locale)) setting(field, gitCard(field, locale).label)
      setting('reviewBranch', reviewBranchCard(locale).label)
      setting('friends', friendsExperiment(locale).label)
    }
  }
  return rows
}
