import { desktopText, type DesktopLocale } from './desktop-language'
import type { SettingsPage } from './palette-settings'

// Keep keyboard navigation in the same order as the sidebar and result headings.
export const settingsPageOrder: readonly SettingsPage[] = [
  'general',
  'boss',
  'appearance',
  'providers',
  'commands',
  'terminal',
  'git',
  'archived',
  'daemon',
  'friends',
  'computer',
  'jev',
  'integrations',
  'experiments',
]

export function cycleSettings<T extends string>(
  pages: readonly T[],
  current: T | undefined,
  direction: -1 | 1,
) {
  if (!pages.length) return
  const index = current ? pages.indexOf(current) : -1
  if (index < 0) return direction === 1 ? pages[0] : pages.at(-1)
  return pages[(index + direction + pages.length) % pages.length]
}

export const matchSources = ['setting', 'group', 'page'] as const
export type MatchSource = (typeof matchSources)[number]

// The page-specific filters already require every term to match. Of those
// terms, the most specific hit determines where this row is displayed.
export function settingSource(
  terms: readonly string[],
  row: { label: string; description?: string },
  group = '',
): MatchSource {
  const text = [row.label, row.description].join(' ').toLowerCase()
  if (!terms.length || terms.some((term) => text.includes(term))) return 'setting'
  const name = group.toLowerCase()
  return terms.some((term) => name.includes(term)) ? 'group' : 'page'
}

export function rankedSettings<T extends { page: SettingsPage; source: MatchSource }>(
  sections: readonly T[],
) {
  return [...sections].sort(
    (a, b) =>
      matchSources.indexOf(a.source) - matchSources.indexOf(b.source) ||
      settingsPageOrder.indexOf(a.page) - settingsPageOrder.indexOf(b.page),
  )
}

// Titles can move between ranked sections when search clears. Match the
// destination on its full page, independent of result order or section key.
export function settingJump(page: SettingsPage, target: string) {
  let anchor: Pick<HTMLElement, 'scrollIntoView'> | null = null
  return {
    bind(item: SettingsPage, id: string, element: typeof anchor) {
      if (item === page && target === id) anchor = element
    },
    reveal(active: SettingsPage | undefined) {
      if (active === page) anchor?.scrollIntoView({ block: 'start' })
      anchor = null
    },
  }
}

export function settingJumpKey(event: {
  key: string
  metaKey: boolean
  altKey: boolean
  ctrlKey: boolean
  shiftKey: boolean
  isComposing?: boolean
}) {
  return (
    !event.metaKey &&
    !event.altKey &&
    !event.ctrlKey &&
    !event.shiftKey &&
    !event.isComposing &&
    (event.key === 'Enter' || event.key === ' ')
  )
}

export type ProviderHeader = { title: string; description: string }

export function providerHeaders(locale: DesktopLocale, query: string, external: boolean) {
  const page = desktopText(locale, 'settings.providers').toLowerCase()
  const terms = query.toLowerCase().trim().split(/\s+/)
  function match(title: string, description: string): ProviderHeader | null {
    const text = (title + ' ' + description).toLowerCase()
    return terms.every((term) => text.includes(term) || page.includes(term))
      ? { title, description }
      : null
  }
  return {
    coding: match(
      desktopText(locale, 'providers.coding_agents'),
      desktopText(locale, external ? 'providers.web_description' : 'providers.description'),
    ),
    inference: match(
      desktopText(locale, 'inference.providers'),
      desktopText(locale, 'inference.description'),
    ),
  }
}
