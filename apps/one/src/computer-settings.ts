import { settingSource, type MatchSource } from './settings-search'
import type { ComputerAppGrant, DaemonSettings, WakuClient } from '@waku/client'

export const monitorIcon =
  'M4 3h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2ZM12 17v4m-4 0h8'

export const computerRows = {
  enabled: {
    title: 'Let Goddard use apps',
    description: 'Computer Use is available with Codex, OpenCode, Grok, and Pi',
    icon: 'M4 17V5a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v12m-16 0h16l2 4H2Z',
  },
  access: {
    title: 'macOS access',
    description: "Grant access to One Computer Use, Goddard's isolated control helper",
    icon: 'M12 22s8-4 8-11V5l-8-3-8 3v6c0 7 8 11 8 11ZM9 12l2 2 4-4',
  },
  screenRecording: {
    title: 'Screen Recording',
    description: 'Captures only the approved app window',
    icon: monitorIcon,
  },
  accessibility: {
    title: 'Accessibility',
    description: 'Posts pointer and keyboard events after approval',
    icon: 'M8 13V4a2 2 0 0 1 4 0v8m0-7a2 2 0 0 1 4 0v7m0-4a2 2 0 0 1 4 0v7a7 7 0 0 1-7 7h-1a7 7 0 0 1-5-2l-5-6a2 2 0 0 1 3-3l3 3V7a2 2 0 0 0-4 0v4',
  },
  apps: {
    title: 'Always allowed apps',
    description: "Goddard pins these grants to the app's bundle ID",
    icon: 'M12 2 3 7v10l9 5 9-5V7ZM3 7l9 5 9-5M12 12v10M7.5 4.5l9 5',
  },
}

export function matchingComputerRows(query: string, local: boolean, source?: MatchSource) {
  const terms = query.trim().toLowerCase().split(/\s+/)
  const matches = (key: keyof typeof computerRows) => {
    const { title, description } = computerRows[key]
    const text = (title + ' ' + description).toLowerCase()
    return (
      terms.every((term) => text.includes(term) || 'computer use'.includes(term)) &&
      (!source || settingSource(terms, { label: title, description }) === source)
    )
  }
  return {
    enabled: matches('enabled'),
    access: local && matches('access'),
    screenRecording: local && matches('screenRecording'),
    accessibility: local && matches('accessibility'),
    apps: matches('apps'),
  }
}

export function computerResults(query: string, local: boolean) {
  return (['setting', 'page'] as const)
    .map((source) => ({ source, rows: matchingComputerRows(query, local, source) }))
    .filter(({ rows }) => Object.values(rows).some(Boolean))
}

export type ComputerEdit = { enabled: boolean } | { revoke: ComputerAppGrant }

export function computerValues(settings: DaemonSettings) {
  return {
    enabled: settings.computer_use_enabled === true,
    apps: (settings.computer_use_allowed_apps ?? []).filter((app) => app.verified === true),
  }
}

export async function editComputerSettings(
  client: WakuClient,
  edit: ComputerEdit,
  current: () => boolean,
) {
  const response = await client.request({ type: 'getSettings' })
  if (
    response.type !== 'settings' ||
    !current() ||
    response.settings.computer_use_experiment_enabled !== true
  )
    throw new Error('Computer Use settings unavailable.')
  const settings = { ...response.settings }
  if ('enabled' in edit) {
    if (settings.computer_use_enabled === edit.enabled) return settings
    settings.computer_use_enabled = edit.enabled
  } else {
    const { bundleId, appName } = edit.revoke
    if (
      !settings.computer_use_allowed_apps.some(
        (app) => app.verified === true && app.bundleId === bundleId && app.appName === appName,
      )
    )
      throw new Error('The app grant changed.')
    settings.computer_use_allowed_apps = settings.computer_use_allowed_apps.filter(
      (app) => app.bundleId !== bundleId,
    )
  }
  const result = await client.request({ type: 'updateSettings', settings })
  if (result.type !== 'ack') throw new Error('Could not update Computer Use settings.')
  return settings
}

export async function probeComputerPermissions(client: WakuClient, prompt: boolean) {
  const result = await client.request({ type: 'probeComputerPermissions', prompt })
  if (result.type !== 'computerPermissions')
    throw new Error('Could not check Computer Use permissions')
  return result.permissions
}
