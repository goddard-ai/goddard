export const SIDEBAR_MIN_WIDTH = 180
export const SIDEBAR_MAX_WIDTH = 420
export const SIDEBAR_DEFAULT_WIDTH = 252
const MAIN_MIN_WIDTH = 360

export type DesktopSidebarLayout = { visible: boolean; width: number }
type StorageAccess = Pick<Storage, 'getItem' | 'setItem'>
const key = (scope: string) => 'goddard.one.sidebar-layout.v1:' + encodeURIComponent(scope)

export function sidebarWidthLimit(viewport: number) {
  return viewport > 0
    ? Math.max(SIDEBAR_MIN_WIDTH, Math.min(SIDEBAR_MAX_WIDTH, viewport - MAIN_MIN_WIDTH))
    : SIDEBAR_MAX_WIDTH
}

export function readDesktopSidebarLayout(
  storage: StorageAccess,
  scope: string,
  legacy?: () => unknown,
): DesktopSidebarLayout {
  const defaults = { visible: true, width: SIDEBAR_DEFAULT_WIDTH }
  try {
    const raw = storage.getItem(key(scope))
    const value: unknown = raw === null ? legacy?.() : JSON.parse(raw)
    if (!value || typeof value !== 'object') return defaults
    const fields = value as Record<string, unknown>
    if (raw === null && fields.app_state_version !== 1) return defaults
    const visible = raw === null ? fields.sidebar_visible : fields.visible
    const width = raw === null ? fields.sidebar_width : fields.width
    return {
      visible: typeof visible === 'boolean' ? visible : true,
      width: typeof width === 'number' && Number.isFinite(width)
        ? Math.max(SIDEBAR_MIN_WIDTH, Math.min(SIDEBAR_MAX_WIDTH, width))
        : SIDEBAR_DEFAULT_WIDTH,
    }
  } catch {
    return defaults
  }
}

export function writeDesktopSidebarLayout(storage: StorageAccess, scope: string, layout: DesktopSidebarLayout) {
  const value = JSON.stringify(layout)
  if (storage.getItem(key(scope)) !== value) storage.setItem(key(scope), value)
}
