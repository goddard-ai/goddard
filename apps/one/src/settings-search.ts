import type { SettingsPage } from './palette-settings'

// Keep keyboard navigation in the same order as the sidebar and result headings.
export const settingsPageOrder: readonly SettingsPage[] = [
  'general',
  'providers',
  'terminal',
  'daemon',
  'friends',
  'computer',
  'jev',
  'experiments',
]

export function cycleSettings(
  pages: readonly SettingsPage[],
  current: SettingsPage | undefined,
  direction: -1 | 1,
) {
  if (!pages.length) return
  const index = current ? pages.indexOf(current) : -1
  if (index < 0) return direction === 1 ? pages[0] : pages.at(-1)
  return pages[(index + direction + pages.length) % pages.length]
}
