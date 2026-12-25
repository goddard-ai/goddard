export const FILES_MIN_WIDTH = 280
const FILES_MAX_WIDTH = 1000

type StorageAccess = Pick<Storage, 'getItem' | 'setItem'>
const key = (scope: string, panel: 'files' | 'git') =>
  `goddard.one.${panel}-width.v1:` + encodeURIComponent(scope)

export function filesWidthLimit(viewport: number, sidebarWidth: number) {
  return viewport > 0
    ? Math.max(FILES_MIN_WIDTH, Math.min(FILES_MAX_WIDTH, viewport - sidebarWidth - 360))
    : FILES_MAX_WIDTH
}

/** The desktop opens a fresh review wide enough for its tree and diff. */
export function reviewPanelWidth(width: number | null, resized: boolean, maximum: number) {
  const requested = resized && width !== null ? width : Math.max(820, width ?? 0)
  return Math.min(maximum, requested)
}

export function readDesktopPanelWidth(storage: StorageAccess, scope: string, panel: 'files' | 'git', legacy?: () => unknown) {
  try {
    const saved = storage.getItem(key(scope, panel))
    let width: unknown
    if (saved !== null) width = Number(saved)
    else {
      const state = legacy?.()
      if (state && typeof state === 'object' && 'app_state_version' in state && state.app_state_version === 1) {
        if (panel === 'git' && 'git_panel_width' in state && state.git_panel_width != null)
          width = state.git_panel_width
        else if ('right_panel_width' in state) width = state.right_panel_width
      }
    }
    return typeof width === 'number' && Number.isFinite(width) && width > 0
      ? Math.min(FILES_MAX_WIDTH, Math.max(FILES_MIN_WIDTH, width))
      : null
  } catch {
    return null
  }
}

export function writeDesktopPanelWidth(storage: StorageAccess, scope: string, panel: 'files' | 'git', width: number) {
  const value = String(width)
  if (storage.getItem(key(scope, panel)) !== value) storage.setItem(key(scope, panel), value)
}
