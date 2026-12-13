const storageKey = 'goddard.one.sidebar-folds.v1'

/** Prefer One's saved disclosures, using the desktop state on first launch. */
export function readSidebarFolds(daemon: string, fallback: readonly string[]): string[] {
  try {
    const stored = JSON.parse(globalThis.localStorage?.getItem(storageKey) ?? '{}')
    const groups: unknown = stored?.[daemon]
    if (Array.isArray(groups) && groups.every((group) => typeof group === 'string')) return groups
  } catch {
    // Use the desktop's state when browser storage is unavailable or malformed.
  }
  return [...fallback]
}

export function writeSidebarFolds(daemon: string, groups: readonly string[]): void {
  try {
    const existing = JSON.parse(globalThis.localStorage?.getItem(storageKey) ?? '{}')
    const stored =
      existing && typeof existing === 'object' && !Array.isArray(existing) ? existing : {}
    globalThis.localStorage?.setItem(storageKey, JSON.stringify({ ...stored, [daemon]: groups }))
  } catch {
    // The current window still retains its disclosure state.
  }
}
