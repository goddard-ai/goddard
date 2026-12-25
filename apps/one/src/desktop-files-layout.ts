export const FILES_MIN_WIDTH = 280
const FILES_MAX_WIDTH = 1000

type StorageAccess = Pick<Storage, 'getItem' | 'setItem'>
const key = (scope: string) => 'goddard.one.files-width.v1:' + encodeURIComponent(scope)

export function filesWidthLimit(viewport: number, sidebarWidth: number) {
  return viewport > 0
    ? Math.max(FILES_MIN_WIDTH, Math.min(FILES_MAX_WIDTH, viewport - sidebarWidth - 360))
    : FILES_MAX_WIDTH
}

export function readDesktopFilesWidth(storage: StorageAccess, scope: string, legacy?: () => unknown) {
  try {
    const saved = storage.getItem(key(scope))
    let width: unknown
    if (saved !== null) width = Number(saved)
    else {
      const state = legacy?.()
      if (state && typeof state === 'object' && 'app_state_version' in state &&
          state.app_state_version === 1 && 'right_panel_width' in state) width = state.right_panel_width
    }
    return typeof width === 'number' && Number.isFinite(width) && width > 0
      ? Math.min(FILES_MAX_WIDTH, Math.max(FILES_MIN_WIDTH, width))
      : null
  } catch {
    return null
  }
}

export function writeDesktopFilesWidth(storage: StorageAccess, scope: string, width: number) {
  const value = String(width)
  if (storage.getItem(key(scope)) !== value) storage.setItem(key(scope), value)
}
