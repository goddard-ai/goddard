import type { DaemonConfig } from './daemon-config'

export type NotificationProfile = string | Promise<string | null>

// Notification Center is shared across launches. Avoid putting a data directory,
// host address or daemon credential into its identifiers or response payloads.
export async function notificationProfile(config: DaemonConfig, owner: string) {
  if (config.kind === 'invalid') return null
  if (config.kind === 'unconfigured' && owner === 'local') return 'local'
  const bytes = new TextEncoder().encode(
    JSON.stringify([
      'one-notifications-v1',
      owner,
      config.kind === 'external' ? config.token : null,
    ]),
  )
  const digest = await crypto.subtle.digest('SHA-256', bytes)
  return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, '0')).join('')
}

export function notificationId(kind: 'task' | 'github-notification', id: string, profile: string) {
  return profile === 'local' ? `${kind}-${id}` : `profile-${profile}-${kind}-${id}`
}
