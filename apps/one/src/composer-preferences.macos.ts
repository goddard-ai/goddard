import { defaultRecentLimit, recentLimit } from './recent-transcripts'
import { importedGuidedReading } from './guided-reading'
import { routingMode, type RoutingMode } from './routing-defaults'
import { favoriteSlots, type FavoriteSlot } from './model-favorites'
import { importedPrompts } from './suggested-prompts'
import { importedSuggestions } from './suggestion-settings'
import { gitPanelEnabled } from './git-experiments'
import { daemonSettingsDirectory } from './desktop-directory.macos'
import { languagePreference, type Language } from './display-preferences'
import { desktopLocale, type DesktopLocale } from './desktop-language'
import { FileManager, ProcessInfo, NSLocale } from 'one/macos/Foundation'
import { legacyTerminalPreferences, type TerminalPreferences } from './terminal-settings'
import { terminalFont } from './terminal-font'
import { activityEnabled } from './github-activity'
import { githubBrowserEnabled } from './git-branch-pulls'
import { githubReferencesEnabled } from './github-reference-preference'

import { voiceBriefingSettings, type VoiceBriefingSettings } from './voice-briefing-settings'

/** Read existing desktop preferences without changing their settings file. */
export function readMacDesktopPreferences(): {
  titleRewrites: boolean
  routing: RoutingMode
  favorites: FavoriteSlot[]
  prompts: ReturnType<typeof importedPrompts>
  suggestions: ReturnType<typeof importedSuggestions>
  autoFetchRemotes: boolean
  autoCommitReminderOnLand: boolean
  autoResolveLandConflicts: boolean
  autoResolveInChat: boolean
  syncWithMerge: boolean
  enterSteers: boolean
  pasteSubmitEnabled: boolean
  pasteSubmitWords: string
  taskReadDelaySeconds: number
  language: Language
  locale: DesktopLocale
  themeMode: 'system' | 'light' | 'dark'
  lightPalette: string
  darkPalette: string
  uiFontFamily: string | null
  codeFontFamily: string | null
  uiFontSize: number
  codeFontSize: number
  terminal: TerminalPreferences
  terminalFontSize: number
  notifyTurnFinished: boolean
  notifyWaitingInput: boolean
  completionSoundEnabled: boolean
  completionSound: string
  completionSoundVolume: number
  starredCompletionSound: boolean
  starredIdleBeforeUnseen: boolean
  preferStarredWhenNothingUnread: boolean
  recentTranscriptLimit: number
  voiceInputDeviceUid: string
  sidebarDayStartHour: number
  employeeChatsInBossPanel: boolean
  sidebarEmployeeGroups: boolean
  sidebarGroupRelatedTasks: boolean
  guidedReading: ReturnType<typeof importedGuidedReading>
  compactOnSend: boolean
  keepScrollOnSend: boolean
  showResponseTokenSpeed: boolean
  threeFingerSwipeNavigation: boolean
  sidebarShortcutTags: boolean
  sidebarComposerDrafts: boolean
  sidebarDraftPreviewColor: 'subtle' | 'accent' | 'loud'
  sidebarPullRequests: boolean
  voiceBriefing: VoiceBriefingSettings
  dictationExperiment: boolean
  dictationEnabled: boolean
  automationsEnabled: boolean
  friendsEnabled: boolean
  workspace: import('./workspace-picker').WorkspacePreferences
  gitPanel: boolean
  worktreeManagement: boolean
  projectsPage: boolean
  reviewQueue: boolean
  githubInbox: boolean
  githubReferences: boolean
  githubBrowser: boolean
  githubActivity: boolean
  dormantAfterDays: number | null
} {
  const development = Boolean(ProcessInfo.processInfo.environment.GODDARD_ONE_DEBUG_VERSION)
  const preferred = NSLocale.preferredLanguages[0]
  const defaults = {
    language: 'system' as const,
    locale: desktopLocale('system', preferred),
    titleRewrites: false,
    routing: 'show_in_model_picker' as const,
    favorites: [] as FavoriteSlot[],
    prompts: importedPrompts({}),
    suggestions: importedSuggestions({}),
    autoFetchRemotes: true,
    autoCommitReminderOnLand: false,
    autoResolveLandConflicts: false,
    autoResolveInChat: false,
    syncWithMerge: false,
    enterSteers: false,
    pasteSubmitEnabled: false,
    pasteSubmitWords: 'bo',
    taskReadDelaySeconds: 4,
    themeMode: 'system' as const,
    lightPalette: 'light',
    darkPalette: 'dark',
    uiFontFamily: null,
    codeFontFamily: null,
    uiFontSize: 14,
    codeFontSize: 13,
    terminal: legacyTerminalPreferences({}),
    terminalFontSize: 13,
    notifyTurnFinished: true,
    notifyWaitingInput: true,
    completionSoundEnabled: false,
    completionSound: 'gentle',
    completionSoundVolume: 1,
    starredCompletionSound: true,
    starredIdleBeforeUnseen: false,
    preferStarredWhenNothingUnread: true,
    recentTranscriptLimit: defaultRecentLimit,
    voiceInputDeviceUid: '',
    sidebarDayStartHour: 4,
    employeeChatsInBossPanel: true,
    sidebarEmployeeGroups: true,
    sidebarGroupRelatedTasks: false,
    guidedReading: importedGuidedReading({}),
    compactOnSend: false,
    keepScrollOnSend: false,
    showResponseTokenSpeed: false,
    threeFingerSwipeNavigation: false,
    sidebarShortcutTags: true,
    sidebarComposerDrafts: false,
    sidebarDraftPreviewColor: 'subtle' as const,
    sidebarPullRequests: false,
    voiceBriefing: voiceBriefingSettings(),
    dictationExperiment: false,
    dictationEnabled: true,
    automationsEnabled: development,
    friendsEnabled: development,
    workspace: { accent: true, syncDefault: false, syncBranches: [] },
    gitPanel: development,
    worktreeManagement: development,
    projectsPage: development,
    reviewQueue: development,
    githubInbox: false,
    githubReferences: development,
    githubBrowser: development,
    githubActivity: development,
    dormantAfterDays: 7 as number | null,
  }
  const directory = daemonSettingsDirectory()
  if (!directory) return defaults
  const files = FileManager.default
  const primary = `${directory}/app.json`
  const legacy = `${directory}/settings.json`
  const path = files.fileExistsAtPath(primary) ? primary : legacy
  try {
    if (!files.fileExistsAtPath(path)) return defaults
    const bytes = files.contents(path)
    if (!bytes) return defaults
    const settings: unknown = JSON.parse(new TextDecoder().decode(bytes))
    if (!settings || typeof settings !== 'object') return defaults
    const value = settings as {
      composer_dictation_experiment_enabled?: unknown
      composer_dictation_enabled?: unknown
      title_rewrites_enabled?: boolean
      local_workspace_accent?: unknown
      default_workspace?: unknown
      new_worktree_default_branch?: unknown
      new_worktree_sync_default_branch?: unknown
      new_worktree_sync_branches?: unknown
      move_fast_break_things?: unknown
      automatic_suggested_actions?: unknown
      status_markers_enabled?: unknown
      action_predictions_enabled?: unknown
      disabled_suggested_actions?: unknown
      auto_fetch_remotes?: unknown
      auto_commit_reminder_on_land?: unknown
      auto_resolve_land_conflicts?: unknown
      auto_resolve_in_chat?: unknown
      sync_with_merge?: unknown
      composer_enter_steers?: unknown
      composer_paste_submit_enabled?: unknown
      composer_paste_submit_word?: unknown
      task_read_delay_seconds?: unknown
      language?: unknown
      theme?: unknown
      ui_font_family?: unknown
      code_font_family?: unknown
      ui_font_size?: unknown
      code_font_size?: unknown
      terminal_copy_on_select?: unknown
      terminal_link_modifier?: unknown
      terminal_open_links_in_mouse_mode?: unknown
      terminal_font_size?: unknown
      notify_turn_finished?: unknown
      notify_waiting_input?: unknown
      completion_sound_enabled?: unknown
      completion_sound?: unknown
      completion_sound_volume?: unknown
      starred_completion_sound?: unknown
      starred_idle_before_unseen?: unknown
      prefer_starred_when_nothing_unread?: unknown
      employee_chats_in_boss_panel?: unknown
      sidebar_employee_groups?: unknown
      sidebar_group_related_tasks?: unknown
      transcript_compact_on_send?: unknown
      transcript_keep_scroll_on_send?: unknown
      show_response_token_speed?: unknown
      three_finger_swipe_navigation?: unknown
      sidebar_shortcut_tags?: unknown
      sidebar_composer_drafts?: unknown
      sidebar_draft_preview_color?: unknown
      github_task_pull_requests_enabled?: unknown
      automations_enabled?: unknown
      friends_enabled?: unknown
      git_panel_enabled?: unknown
      git_worktree_management_enabled?: unknown
      projects_page_enabled?: unknown
      review_queue_enabled?: unknown
      github_enabled?: unknown
      github_inbox_enabled?: unknown
      github_references_enabled?: unknown
      github_browser_enabled?: unknown
      github_activity_enabled?: unknown
      dormant_after_days?: unknown
      recent_transcript_limit?: unknown
      voice_input_device_uid?: unknown
      sidebar_day_start_hour?: unknown
    }
    const delay = value.task_read_delay_seconds
    const fontSize = (size: unknown, fallback: number) =>
      typeof size === 'number' && Number.isFinite(size) ? Math.min(24, Math.max(9, size)) : fallback
    const theme = value.theme
    const mode = typeof theme === 'object' && theme !== null && 'mode' in theme ? theme.mode : theme
    const themeMode =
      mode === 'light' || mode === 'dark'
        ? mode
        : mode === 'gruvbox_light_hard' || mode === 'everforest_light' || mode === 'kanagawa_light'
          ? 'light'
          : mode === 'gruvbox_dark' || mode === 'everforest_dark' || mode === 'zenburn_dark'
            ? 'dark'
            : 'system'
    const namedTheme = typeof theme === 'string' ? theme : undefined
    const slots =
      typeof theme === 'object' && theme !== null
        ? (theme as { light?: unknown; dark?: unknown })
        : {}
    return {
      titleRewrites: value.title_rewrites_enabled === true,
      routing: routingMode(settings),
      favorites: favoriteSlots(settings, Infinity),
      prompts: importedPrompts(value),
      suggestions: importedSuggestions(value),
      autoFetchRemotes: value.auto_fetch_remotes !== false,
      autoCommitReminderOnLand: value.auto_commit_reminder_on_land === true,
      autoResolveLandConflicts: value.auto_resolve_land_conflicts === true,
      autoResolveInChat: value.auto_resolve_in_chat === true,
      syncWithMerge: value.sync_with_merge === true,
      enterSteers: value.composer_enter_steers === true,
      pasteSubmitEnabled: value.composer_paste_submit_enabled === true,
      pasteSubmitWords: typeof value.composer_paste_submit_word === 'string' ? value.composer_paste_submit_word : 'bo',
      language: languagePreference(value.language),
      locale: desktopLocale(value.language, preferred),
      themeMode,
      uiFontSize: fontSize(value.ui_font_size, 14),
      codeFontSize: fontSize(value.code_font_size, 13),
      terminal: legacyTerminalPreferences(value),
      terminalFontSize: terminalFont(value).size,
      notifyTurnFinished: value.notify_turn_finished !== false,
      notifyWaitingInput: value.notify_waiting_input !== false,
      completionSoundEnabled: value.completion_sound_enabled === true,
      completionSound:
        typeof value.completion_sound === 'string' ? value.completion_sound : 'gentle',
      completionSoundVolume:
        typeof value.completion_sound_volume === 'number' &&
        Number.isFinite(value.completion_sound_volume)
          ? Math.min(2, Math.max(0, value.completion_sound_volume))
          : 1,
      starredCompletionSound: value.starred_completion_sound !== false,
      starredIdleBeforeUnseen: value.starred_idle_before_unseen === true,
      preferStarredWhenNothingUnread: value.prefer_starred_when_nothing_unread !== false,
      employeeChatsInBossPanel: value.employee_chats_in_boss_panel !== false,
      sidebarEmployeeGroups: value.sidebar_employee_groups !== false,
      sidebarGroupRelatedTasks: value.sidebar_group_related_tasks === true,
      voiceBriefing: voiceBriefingSettings(value),
      dictationExperiment: value.composer_dictation_experiment_enabled === true,
      dictationEnabled: value.composer_dictation_enabled !== false,
      guidedReading: importedGuidedReading(settings),
      compactOnSend: value.transcript_compact_on_send === true,
      keepScrollOnSend: value.transcript_keep_scroll_on_send === true,
      showResponseTokenSpeed: value.show_response_token_speed === true,
      threeFingerSwipeNavigation: value.three_finger_swipe_navigation === true,
      sidebarShortcutTags: value.sidebar_shortcut_tags !== false,
      sidebarComposerDrafts: value.sidebar_composer_drafts === true,
      sidebarPullRequests:
        typeof value.github_task_pull_requests_enabled === 'boolean'
          ? value.github_task_pull_requests_enabled
          : value.github_enabled === true,
      automationsEnabled: typeof value.automations_enabled === 'boolean' ? value.automations_enabled : development,
      friendsEnabled: typeof value.friends_enabled === 'boolean' ? value.friends_enabled : development,
      workspace: {
        defaultWorkspace:
          value.default_workspace === 'local' || value.default_workspace === 'new_worktree'
            ? value.default_workspace
            : 'last_used',
        defaultBase: value.new_worktree_default_branch === true,
        accent: value.local_workspace_accent !== false,
        syncDefault: value.new_worktree_sync_default_branch === true,
        syncBranches: Array.isArray(value.new_worktree_sync_branches)
          ? value.new_worktree_sync_branches.filter((item): item is string => typeof item === 'string')
          : [],
      },
      gitPanel: gitPanelEnabled(value.git_panel_enabled, development),
      worktreeManagement: gitPanelEnabled(value.git_worktree_management_enabled, development),
      projectsPage: gitPanelEnabled(value.projects_page_enabled, development),
      reviewQueue: gitPanelEnabled(value.review_queue_enabled, development),
      githubInbox:
        typeof value.github_inbox_enabled === 'boolean'
          ? value.github_inbox_enabled
          : value.github_enabled === true,
      githubReferences: githubReferencesEnabled(value, development),
      githubBrowser: githubBrowserEnabled(value, development),
      githubActivity: activityEnabled(value, development),
      sidebarDraftPreviewColor:
        value.sidebar_draft_preview_color === 'accent' ||
        value.sidebar_draft_preview_color === 'loud'
          ? value.sidebar_draft_preview_color
          : 'subtle',
      dormantAfterDays:
        value.dormant_after_days === null
          ? null
          : typeof value.dormant_after_days === 'number' &&
              Number.isInteger(value.dormant_after_days) &&
              value.dormant_after_days >= 0 &&
              value.dormant_after_days <= 0xffffffff
            ? value.dormant_after_days
            : defaults.dormantAfterDays,
      recentTranscriptLimit: recentLimit(value.recent_transcript_limit),
      voiceInputDeviceUid:
        typeof value.voice_input_device_uid === 'string' ? value.voice_input_device_uid : '',
      sidebarDayStartHour:
        typeof value.sidebar_day_start_hour === 'number' &&
        Number.isInteger(value.sidebar_day_start_hour)
          ? Math.min(6, Math.max(0, value.sidebar_day_start_hour))
          : 4,
      uiFontFamily:
        typeof value.ui_font_family === 'string' ? value.ui_font_family.trim() || null : null,
      codeFontFamily:
        typeof value.code_font_family === 'string' ? value.code_font_family.trim() || null : null,
      lightPalette:
        typeof slots.light === 'string'
          ? slots.light
          : themeMode === 'light' && namedTheme
            ? namedTheme
            : 'light',
      darkPalette:
        typeof slots.dark === 'string'
          ? slots.dark
          : themeMode === 'dark' && namedTheme
            ? namedTheme
            : 'dark',
      taskReadDelaySeconds:
        typeof delay === 'number' && Number.isInteger(delay) && delay >= 0 && delay <= 0xffffffff
          ? delay
          : defaults.taskReadDelaySeconds,
    }
  } catch {
    return defaults
  }
}
