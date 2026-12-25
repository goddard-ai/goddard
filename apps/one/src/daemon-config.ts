export type DaemonConfig =
  | { kind: 'external'; address: string; token: string }
  | { kind: 'unconfigured' }
  | { kind: 'invalid'; message: string }

/** Match the existing desktop's external-daemon override semantics. */
export function externalDaemonConfig(
  environment: Record<string, string | undefined>,
): DaemonConfig {
  const address = environment.GODDARD_DAEMON_ADDRESS?.trim()
  const token = environment.GODDARD_DAEMON_TOKEN
  if (address && token) return { kind: 'external', address, token }
  if (address)
    return {
      kind: 'invalid',
      message:
        'GODDARD_DAEMON_ADDRESS is set but GODDARD_DAEMON_TOKEN is missing; set both or neither.',
    }
  if (token)
    return {
      kind: 'invalid',
      message:
        'GODDARD_DAEMON_TOKEN is set but GODDARD_DAEMON_ADDRESS is missing; set both or neither.',
    }
  return { kind: 'unconfigured' }
}

/** Keep daemon-specific desktop state separate for explicit preview directories. */
export function desktopPreferencesIdentity(config: DaemonConfig, developmentDirectory?: string): string {
  if (config.kind === 'external') return config.address
  const directory = developmentDirectory?.trim()
  return directory ? JSON.stringify(['local', directory]) : 'local'
}

/** Scope browser-only UI state without exposing an external daemon credential. */
export async function daemonTreeScope(config: DaemonConfig): Promise<string | null> {
  if (config.kind === 'invalid') return null
  if (config.kind === 'unconfigured') return 'local'
  const data = new TextEncoder().encode(
    JSON.stringify(['one-files-tree-v1', config.address, config.token]),
  )
  const digest = await crypto.subtle.digest('SHA-256', data)
  return (
    'external-tree-v1:' +
    Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, '0')).join('')
  )
}
