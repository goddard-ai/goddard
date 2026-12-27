import { desktopText, type DesktopLocale } from './desktop-language'
import { generalGitFields, type GeneralGitField } from './git-experiments'

const cards = {
  syncWithMerge: {
    label: 'settings.sync_strategy',
    description: 'settings.sync_strategy_description',
    options: ['settings.sync_strategy_rebase', 'settings.sync_strategy_merge'],
    icon: 'M6 3v12m12-6a9 9 0 0 1-9 9M6 15a3 3 0 1 0 0 6 3 3 0 0 0 0-6M18 3a3 3 0 1 0 0 6 3 3 0 0 0 0-6',
  },
  autoFetchRemotes: {
    label: 'settings.auto_fetch_remotes',
    description: 'settings.auto_fetch_remotes_description',
    icon: 'M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4M7 10l5 5 5-5M12 15V3',
  },
  autoResolveInChat: {
    label: 'settings.sync_conflict_handling',
    description: 'settings.sync_conflict_handling_description',
    options: ['settings.conflict_handling_dialog', 'settings.conflict_handling_new_chat'],
    icon: 'M10.3 3.9 1.8 18A2 2 0 0 0 3.5 21h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0ZM12 9v4m0 4h.01',
  },
  autoResolveLandConflicts: {
    label: 'settings.land_conflict_handling',
    description: 'settings.land_conflict_handling_description',
    options: ['settings.conflict_handling_dialog', 'settings.conflict_handling_task_chat'],
    icon: 'M7.86 2h8.28L22 7.86v8.28L16.14 22H7.86L2 16.14V7.86ZM12 8v4m0 4h.01',
  },
  autoCommitReminderOnLand: {
    label: 'settings.land_commit_reminder',
    description: 'settings.land_commit_reminder_description',
    icon: 'M2 12h6m8 0h6m-6 0a4 4 0 1 1-8 0 4 4 0 0 1 8 0',
  },
} as const

export function generalGitCards(locale: DesktopLocale, query: string) {
  const group = desktopText(locale, 'settings.group_git')
  const page = desktopText(locale, 'settings.general')
  const terms = query.toLowerCase().trim().split(/\s+/)
  return generalGitFields.flatMap((field: GeneralGitField) => {
    const card = cards[field]
    const label = desktopText(locale, card.label)
    const description = desktopText(locale, card.description)
    const options =
      'options' in card ? card.options.map((key) => desktopText(locale, key)) : undefined
    const text = [page, group, label, description, ...(options ?? [])].join(' ').toLowerCase()
    return terms.every((term) => text.includes(term))
      ? [{ field, label, description, options, icon: card.icon }]
      : []
  })
}
