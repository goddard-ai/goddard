export const gitHeaderHeight = 48
export const gitTopMinimum = 140
const maximum = 1200
const defaultHeight = 280

export function gitTopLimit(available: number) {
  return available > 0 ? Math.max(gitTopMinimum, Math.min(maximum, available - gitHeaderHeight - 140)) : maximum
}

export function fitGitTop(height: number, limit = maximum) {
  return Math.min(
    limit,
    Math.max(gitTopMinimum, Number.isFinite(height) && height > 0 ? height : defaultHeight),
  )
}

export function resizeGitTop(key: string, height: number, limit: number) {
  switch (key) {
    case 'ArrowUp':
      return fitGitTop(height - 10, limit)
    case 'ArrowDown':
      return fitGitTop(height + 10, limit)
    case 'Home':
      return gitTopMinimum
    case 'End':
      return limit
    default:
      return null
  }
}

const key = (scope: string) => 'goddard.one.git-top-height.v1:' + encodeURIComponent(scope)

export function readGitTop(storage: Pick<Storage, 'getItem'>, scope: string, legacy: unknown) {
  try {
    const stored = storage.getItem(key(scope))
    if (stored !== null) return fitGitTop(Number(stored))
  } catch {}
  if (
    legacy &&
    typeof legacy === 'object' &&
    'app_state_version' in legacy &&
    legacy.app_state_version === 1 &&
    'git_panel_top_height' in legacy &&
    typeof legacy.git_panel_top_height === 'number'
  )
    return fitGitTop(legacy.git_panel_top_height)
  return defaultHeight
}

export function writeGitTop(storage: Pick<Storage, 'setItem'>, scope: string, height: number) {
  storage.setItem(key(scope), String(fitGitTop(height)))
}
