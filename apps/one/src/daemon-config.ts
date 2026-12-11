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
