import type { NotificationProfile } from './notification-profile'
import { One } from 'one'
import { NSApplication } from 'one/macos/AppKit'
import { playCompletionSound } from './completion-sound.macos'
import { createTaskNotificationObserver, type TaskNotificationPreferences } from './task-notification-observer'

export function createTaskNotifications(
  preferences: () => TaskNotificationPreferences,
  profile?: NotificationProfile,
  remote?: { hostId: string; scope: () => Promise<string | null> },
) {
  return createTaskNotificationObserver({
    notifications: One.Notifications,
    isActive: async () => (await NSApplication.shared).isActive,
    playSound: playCompletionSound,
  }, preferences, profile, remote)
}
