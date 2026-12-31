import { desktopLocale, desktopText, type DesktopLocale } from './desktop-language'

const languages = ['system', 'english', 'simplified-chinese', 'japanese'] as const
export type Language = (typeof languages)[number]
export const draftColors = ['subtle', 'accent', 'loud'] as const
const readDelays = [0, 2, 4, 8, 15]
const dormantDays = [1, 2, 3, 7, 14, 30, null]
export type DisplayPreferences = {
  taskReadDelaySeconds: number
  dormantAfterDays: number | null
  starredIdleBeforeUnseen: boolean
  preferStarredWhenNothingUnread: boolean
  language: Language
  enterSteers: boolean
  pasteSubmitEnabled: boolean
  pasteSubmitWords: string
  compactOnSend: boolean
  keepScrollOnSend: boolean
  showResponseTokenSpeed: boolean
  threeFingerSwipeNavigation: boolean
  sidebarShortcutTags: boolean
  sidebarComposerDrafts: boolean
  sidebarDraftPreviewColor: (typeof draftColors)[number]
  employeeChatsInBossPanel: boolean
  sidebarEmployeeGroups: boolean
  sidebarGroupRelatedTasks: boolean
  recentTranscriptLimit: number
  voiceInputDeviceUid: string
  sidebarDayStartHour: number
}
export function languagePreference(value: unknown): Language {
  return languages.find((language) => language === value) ?? 'system'
}
export function languageChoices(locale: DesktopLocale) {
  return [
    { value: 'system', label: desktopText(locale, 'language.system') },
    { value: 'english', label: 'English' },
    { value: 'simplified-chinese', label: '简体中文' },
    { value: 'japanese', label: '日本語' },
  ]
}

function key(owner: string, field: keyof DisplayPreferences) {
  return JSON.stringify(['goddard.one.display.v1', owner, field])
}
function edit(field: keyof DisplayPreferences, value: string): Partial<DisplayPreferences> | undefined {
  switch (field) {
    case 'language': {
      const language = languages.find((candidate) => candidate === value)
      if (language) return { language }
      break
    }
    case 'sidebarDraftPreviewColor': {
      const color = draftColors.find((candidate) => candidate === value)
      if (color) return { sidebarDraftPreviewColor: color }
      break
    }
    case 'taskReadDelaySeconds':
      if (readDelays.some((seconds) => String(seconds) === value))
        return { taskReadDelaySeconds: Number(value) }
      break
    case 'dormantAfterDays': {
      const days = dormantDays.find((days) => String(days) === value)
      if (days !== undefined) return { dormantAfterDays: days }
      break
    }
    case 'pasteSubmitWords':
      return { pasteSubmitWords: value.trim() }
    case 'recentTranscriptLimit':
      if (/^(0|[1-9][0-9]?|100)$/.test(value)) return { recentTranscriptLimit: Number(value) }
      break
    case 'voiceInputDeviceUid':
      return { voiceInputDeviceUid: value }
    case 'sidebarDayStartHour':
      if (/^[0-6]$/.test(value)) return { sidebarDayStartHour: Number(value) }
      break
    default:
      if (value === 'true' || value === 'false') return { [field]: value === 'true' }
  }
}
export function restoreDisplayPreferences(
  owner: string,
  base: DisplayPreferences,
  preferred: string,
  storage: Pick<Storage, 'getItem'>,
) {
  const next = {
    language: base.language,
    taskReadDelaySeconds: base.taskReadDelaySeconds,
    dormantAfterDays: base.dormantAfterDays,
    starredIdleBeforeUnseen: base.starredIdleBeforeUnseen,
    preferStarredWhenNothingUnread: base.preferStarredWhenNothingUnread,
    enterSteers: base.enterSteers,
    pasteSubmitEnabled: base.pasteSubmitEnabled,
    pasteSubmitWords: base.pasteSubmitWords,
    compactOnSend: base.compactOnSend,
    keepScrollOnSend: base.keepScrollOnSend,
    showResponseTokenSpeed: base.showResponseTokenSpeed,
    threeFingerSwipeNavigation: base.threeFingerSwipeNavigation,
    sidebarShortcutTags: base.sidebarShortcutTags,
    sidebarComposerDrafts: base.sidebarComposerDrafts,
    sidebarDraftPreviewColor: base.sidebarDraftPreviewColor,
    employeeChatsInBossPanel: base.employeeChatsInBossPanel,
    sidebarEmployeeGroups: base.sidebarEmployeeGroups,
    sidebarGroupRelatedTasks: base.sidebarGroupRelatedTasks,
    recentTranscriptLimit: base.recentTranscriptLimit,
    voiceInputDeviceUid: base.voiceInputDeviceUid,
    sidebarDayStartHour: base.sidebarDayStartHour,
  }
  for (const field of Object.keys(next) as (keyof DisplayPreferences)[]) {
    try {
      const value = storage.getItem(key(owner, field))
      if (value !== null) Object.assign(next, edit(field, value))
    } catch {}
  }
  return { ...next, locale: desktopLocale(next.language, preferred) }
}

export function saveDisplayPreference(
  owner: string,
  field: keyof DisplayPreferences,
  value: string,
  preferred: string,
  storage: Pick<Storage, 'setItem'>,
) {
  const patch = edit(field, value)
  if (!patch) throw new Error('Invalid display preference')
  storage.setItem(key(owner, field), value)
  return patch.language ? { ...patch, locale: desktopLocale(patch.language, preferred) } : patch
}

export const sidebarTitles = {
  recentTranscriptLimit: 'settings.recent_transcript_limit',
  sidebarDayStartHour: 'settings.sidebar_day_start',
  sidebarGroupRelatedTasks: 'settings.sidebar_group_related_tasks',
  taskReadDelaySeconds: 'settings.task_read_delay',
  dormantAfterDays: 'settings.dormant_after',
  starredIdleBeforeUnseen: 'settings.starred_idle_before_unseen',
  preferStarredWhenNothingUnread: 'settings.prefer_starred_when_nothing_unread',
  sidebarShortcutTags: 'settings.sidebar_shortcut_tags',
  sidebarComposerDrafts: 'settings.sidebar_composer_drafts',
  enterSteers: 'settings.composer_enter_steers',
  pasteSubmitEnabled: 'settings.composer_paste_submit',
  pasteSubmitWords: 'settings.composer_paste_submit_word',
  keepScrollOnSend: 'settings.transcript_keep_scroll_on_send',
  threeFingerSwipeNavigation: 'settings.three_finger_swipe_navigation',
} as const
export function sidebarSettings(
  locale: DesktopLocale,
  query: string,
  nextUnreadHint?: string,
  recentLimit = 3,
) {
  const t = (key: Parameters<typeof desktopText>[1]) => desktopText(locale, key)
  const unread = t('command_palette.go_to_next_unread_completion')
  const action = nextUnreadHint ? `${unread} (${nextUnreadHint})` : unread
  function delayLabel(value: string) {
    return value === '0'
      ? t('settings.task_read_delay_immediate')
      : desktopText(locale, 'settings.task_read_delay_seconds', { count: value })
  }
  function dormantLabel(value: string) {
    if (value === 'null') return t('settings.dormant_after_never')
    return value === '1'
      ? t('settings.dormant_after_one_day')
      : desktopText(locale, 'settings.dormant_after_days', { count: value })
  }
  const terms = query.trim().toLowerCase().split(/\s+/)
  const limits = [...new Set([...Array.from({ length: 21 }, (_, index) => index), 50, 100, recentLimit])]
    .sort((a, b) => a - b)
    .map((value) => ({ value: String(value), label: String(value) }))
  const dayOptions = Array.from({ length: 7 }, (_, hour) => ({
    value: String(hour),
    label:
      hour === 0
        ? t('settings.sidebar_day_start_midnight')
        : desktopText(locale, 'settings.sidebar_day_start_am', { hour }),
  }))
  return (Object.keys(sidebarTitles) as (keyof typeof sidebarTitles)[])
    .map((field) => {
      const title = sidebarTitles[field]
      // GPUI accepts imported durations outside the menu presets.
      const formatValue =
        field === 'taskReadDelaySeconds'
          ? delayLabel
          : field === 'dormantAfterDays'
            ? dormantLabel
            : undefined
      const options = formatValue
        ? (field === 'taskReadDelaySeconds' ? readDelays : dormantDays).map((value) => ({
            value: String(value),
            label: formatValue(String(value)),
          }))
        : field === 'recentTranscriptLimit'
          ? limits
          : field === 'sidebarDayStartHour'
            ? dayOptions
            : []
      return {
        field,
        label: t(title),
        description: desktopText(locale, `${title}_description`, {
          modifier: '⌘',
          keys: field === 'sidebarShortcutTags' ? '⌘1–⌘9' : action,
          action,
        }),
        formatValue,
        options,
      }
    })
    .filter((row) => {
      const text = [
        t('settings.general'),
        t('settings.group_sessions'),
        row.label,
        row.description,
        ...row.options.map((o) => o.label),
      ]
        .join(' ')
        .toLowerCase()
      return terms.every((term) => text.includes(term))
    })
}
