import type { ComputerAppGrant, DaemonSettings, PendingPermission, WakuClient } from '@waku/client'

const prefix = 'goddard-computer-use:'

export function computerUseEnabled(settings: DaemonSettings) {
  return settings.computer_use_enabled === true && settings.computer_use_experiment_enabled === true
}

// Match ComputerApprovalId::app_grant and the REPL's permission options. A
// provider option named "always" by itself must never change desktop grants.
export function computerAppGrant(permission: PendingPermission): ComputerAppGrant | null {
  if (!permission.requestId.startsWith(prefix)) return null
  const encoded = permission.requestId.slice(prefix.length)
  if (!/^[A-Za-z0-9_-]+$/.test(encoded)) return null
  try {
    const base64 = encoded.replace(/-/g, '+').replace(/_/g, '/')
    const padded = base64.padEnd(Math.ceil(base64.length / 4) * 4, '=')
    const binary = atob(padded)
    if (btoa(binary) !== padded) return null
    const bytes = Uint8Array.from(binary, (char) => char.charCodeAt(0))
    const value = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes))
    const { bundle_id: bundleId, app_name: appName, scope, nonce } = value
    if (
      typeof nonce !== 'string' ||
      !nonce ||
      typeof appName !== 'string' ||
      !appName.trim() ||
      typeof bundleId !== 'string' ||
      !bundleId.trim() ||
      scope !== 'app:' + bundleId ||
      permission.titleI18n?.key !== 'computer_use.allow_control' ||
      permission.titleI18n.args?.app !== appName ||
      !permission.options.some((option) => option.id === 'task' && option.allow) ||
      !permission.options.some((option) => option.id === 'always' && option.allow)
    )
      return null
    return { bundleId, appName, verified: true }
  } catch {
    return null
  }
}

export async function hasComputerGrant(client: WakuClient, grant: ComputerAppGrant) {
  const result = await client.request({ type: 'getSettings' }, undefined, undefined, {
    timeoutMs: 3000,
  })
  return (
    result.type === 'settings' &&
    computerUseEnabled(result.settings) &&
    result.settings.computer_use_allowed_apps?.some(
      (saved) => saved.verified === true && saved.bundleId === grant.bundleId,
    )
  )
}

export async function rememberComputerGrant(
  client: WakuClient,
  grant: ComputerAppGrant,
  current: () => boolean,
) {
  // The daemon replaces its settings document. Start from a fresh copy on
  // the responding host, even if we just checked a saved grant on arrival.
  const result = await client.request({ type: 'getSettings' })
  if (!current() || !client.connected) return
  if (result.type !== 'settings' || !computerUseEnabled(result.settings))
    throw new Error('Computer Use settings unavailable.')
  const settings = result.settings
  const apps = settings.computer_use_allowed_apps.filter((app) => app.bundleId !== grant.bundleId)
  const response = await client.request({
    type: 'updateSettings',
    settings: { ...settings, computer_use_allowed_apps: [...apps, grant] },
  })
  if (response.type !== 'ack') throw new Error('Could not save the app grant.')
}
