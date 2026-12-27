import type { TaskNotificationPreferences } from './task-notification-observer'
import { desktopText, type DesktopLocale } from './desktop-language'

// Crystal is reserved for starred projects.
export const completionSounds = ['bleep', 'gentle', 'bubble', 'chime', 'retro'] as const
export function soundLabel(name: string) {
  const sound =
    name === 'crystal' || completionSounds.some((item) => item === name) ? name : 'gentle'
  return sound[0]!.toUpperCase() + sound.slice(1)
}
export type NotificationEdit = {
  [K in keyof TaskNotificationPreferences]: { field: K; value: TaskNotificationPreferences[K] }
}[keyof TaskNotificationPreferences]

const toggles = [
  'notifyTurnFinished',
  'notifyWaitingInput',
  'completionSoundEnabled',
  'starredCompletionSound',
] as const

function preferenceKey(owner: string, field: keyof TaskNotificationPreferences) {
  return JSON.stringify(['goddard.one.notifications.v1', owner, field])
}

export function saveNotificationEdit(
  owner: string,
  edit: NotificationEdit,
  storage: Pick<Storage, 'setItem'>,
) {
  storage.setItem(preferenceKey(owner, edit.field), JSON.stringify(edit.value))
}

export function notificationOverrides(owner: string, storage: Pick<Storage, 'getItem'>) {
  const overrides: Partial<TaskNotificationPreferences> = {}
  for (const field of [...toggles, 'completionSound', 'completionSoundVolume'] as const) {
    try {
      const value: unknown = JSON.parse(storage.getItem(preferenceKey(owner, field)) ?? 'null')
      if (field === 'completionSound') {
        if (typeof value === 'string' && completionSounds.some((sound) => sound === value))
          overrides[field] = value
      } else if (field === 'completionSoundVolume') {
        if (typeof value === 'number' && Number.isFinite(value))
          overrides[field] = Math.max(0, Math.min(2, value))
      } else if (typeof value === 'boolean') overrides[field] = value
    } catch {
      // Fall back to the desktop profile for this field only.
    }
  }
  return overrides
}

export function volumeKey(value: number, key: string) {
  switch (key) {
    case 'Home':
      return 0
    case 'End':
      return 2
    case 'ArrowUp':
    case 'ArrowRight':
      return Math.min(2, value + 0.1)
    case 'ArrowDown':
    case 'ArrowLeft':
      return Math.max(0, value - 0.1)
  }
}

export function notificationCards(locale: DesktopLocale, query: string, enabled: boolean) {
  const title = desktopText(locale, 'settings.group_notifications')
  const page = desktopText(locale, 'settings.general')
  const terms = query.trim().toLowerCase().split(/\s+/)
  const bell = 'M18 8a6 6 0 0 0-12 0c0 7-3 7-3 9h18c0-2-3-2-3-9M10 21a2 2 0 0 0 4 0'
  function row(
    field: keyof TaskNotificationPreferences,
    icon: string,
    label: string,
    description = '',
  ) {
    const text = [page, title, label, description].join(' ').toLowerCase()
    return terms.every((term) => text.includes(term)) ? { field, icon, label, description } : null
  }
  const banners = [
    row(
      'notifyTurnFinished',
      bell,
      desktopText(locale, 'settings.finished_turn_notification'),
      desktopText(locale, 'settings.finished_turn_notification_description'),
    ),
    row(
      'notifyWaitingInput',
      'M3 13l3-9h12l3 9v7H3zM3 13h5l2 3h4l2-3h5',
      desktopText(locale, 'settings.waiting_input_notification'),
      desktopText(locale, 'settings.waiting_input_notification_description'),
    ),
  ]
  const sound = [
    row(
      'completionSoundEnabled',
      bell,
      desktopText(locale, 'settings.completion_sound'),
      desktopText(locale, 'settings.completion_sound_description'),
    ),
    enabled &&
      row(
        'completionSound',
        'M11 4 5 9H2v6h3l6 5zM15 9a4 4 0 0 1 0 6M18 5a9 9 0 0 1 0 14',
        desktopText(locale, 'settings.completion_sound_name'),
      ),
    enabled &&
      row(
        'completionSoundVolume',
        'M3 19a10 10 0 1 1 18 0ZM12 14l4-5',
        desktopText(locale, 'settings.completion_sound_volume'),
      ),
    enabled &&
      row(
        'starredCompletionSound',
        'm12 2 3 6 7 1-5 5 1 7-6-3-6 3 1-7-5-5 7-1z',
        desktopText(locale, 'settings.completion_sound_starred'),
        desktopText(locale, 'settings.completion_sound_starred_description'),
      ),
  ]
  return [banners, sound]
    .map((rows) => rows.filter((row) => !!row))
    .filter((rows) => rows.length > 0)
}
