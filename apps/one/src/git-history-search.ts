import type { CommitSearchScope } from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'

export function historyScope(
  locale: DesktopLocale,
  branch: string,
  searchBase: boolean,
  baseBranch: string | null,
  allRefs: boolean,
) {
  const current = searchBase
    ? (baseBranch ?? desktopText(locale, 'git_panel.search_default_base'))
    : branch
  const all = desktopText(locale, 'git_panel.search_all_refs')
  const scope: CommitSearchScope = allRefs
    ? { type: 'allRefs' }
    : searchBase
      ? { type: 'base', branch: baseBranch }
      : { type: 'head' }
  return { current, all, scope }
}

export function historySearchKey(
  event: Pick<KeyboardEvent, 'key' | 'altKey' | 'metaKey' | 'ctrlKey' | 'shiftKey' | 'repeat'>,
  composing: boolean | undefined,
  query: string,
  count: number,
  failed: boolean,
) {
  if (composing || event.altKey || event.metaKey || event.ctrlKey || event.shiftKey) return null
  if (event.key === 'Escape' && query) return 'clear'
  if (!query.trim()) return null
  if (event.key === 'Enter' && !event.repeat) {
    if (count) return 'open'
    if (failed) return 'retry'
  }
  if (!count) return null
  if (event.key === 'ArrowDown') return 1
  if (event.key === 'ArrowUp') return -1
  return null
}

export function historySelection(index: number, length: number, delta: 1 | -1) {
  if (!length) return 0
  return (Math.min(index, length - 1) + length + delta) % length
}

export function historySearchChange(
  previous: string,
  next: string,
  history: string,
  allRefs: boolean,
) {
  if (previous.trim() === next.trim()) return null
  return {
    key: JSON.stringify([history, next.trim(), allRefs]),
    offset: 0,
    retry: 0,
    delay: next.trim() ? 180 : 0,
  }
}

// Closing from the overview returns to the live search or to the panel.
// A virtualized row can disappear or move while its diff is open.
export function restoreHistoryFocus(
  input: HTMLInputElement | null,
  fallback: Pick<HTMLElement, 'focus'> | null = null,
) {
  if (input?.value.trim()) input.focus()
  else (input?.closest('aside') ?? fallback)?.focus()
}
