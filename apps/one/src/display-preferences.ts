import { desktopLocale, desktopText, type DesktopLocale } from './desktop-language'

const languages = ['system', 'english', 'simplified-chinese', 'japanese'] as const
export type Language = (typeof languages)[number]
export const draftColors = ['subtle', 'accent', 'loud'] as const
export type DisplayPreferences = {
  language: Language
  compactOnSend: boolean
  keepScrollOnSend: boolean
  showResponseTokenSpeed: boolean
  sidebarComposerDrafts: boolean
  sidebarDraftPreviewColor: (typeof draftColors)[number]
  employeeChatsInBossPanel: boolean
  sidebarEmployeeGroups: boolean
  sidebarGroupRelatedTasks: boolean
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
    compactOnSend: base.compactOnSend,
    keepScrollOnSend: base.keepScrollOnSend,
    showResponseTokenSpeed: base.showResponseTokenSpeed,
    sidebarComposerDrafts: base.sidebarComposerDrafts,
    sidebarDraftPreviewColor: base.sidebarDraftPreviewColor,
    employeeChatsInBossPanel: base.employeeChatsInBossPanel,
    sidebarEmployeeGroups: base.sidebarEmployeeGroups,
    sidebarGroupRelatedTasks: base.sidebarGroupRelatedTasks,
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
  sidebarDayStartHour: 'settings.sidebar_day_start',
  sidebarGroupRelatedTasks: 'settings.sidebar_group_related_tasks',
  sidebarComposerDrafts: 'settings.sidebar_composer_drafts',
  keepScrollOnSend: 'settings.transcript_keep_scroll_on_send',
} as const
export function sidebarSettings(locale: DesktopLocale, query: string) {
  const t = (key: Parameters<typeof desktopText>[1]) => desktopText(locale, key)
  const terms = query.trim().toLowerCase().split(/\s+/)
  const options = Array.from({ length: 7 }, (_, hour) => ({
    value: String(hour),
    label:
      hour === 0
        ? t('settings.sidebar_day_start_midnight')
        : desktopText(locale, 'settings.sidebar_day_start_am', { hour }),
  }))
  return (Object.keys(sidebarTitles) as (keyof typeof sidebarTitles)[])
    .map((field) => {
      const title = sidebarTitles[field]
      return {
        field,
        label: t(title),
        description: t(`${title}_description`),
        options: field === 'sidebarDayStartHour' ? options : [],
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
