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

// GPUI stores a logical row index, including headers and spacers. One has
// a continuous scroller. Approximate the first import with GPUI's virtual
// list estimate (51px card + 1px gap) after the 32px Search row.
function legacySidebarTop(state: unknown) {
  if (!state || typeof state !== 'object' ||
      !('app_state_version' in state) || state.app_state_version !== 1 ||
      !('sidebar_scroll' in state)) return 0
  const offset = state.sidebar_scroll
  if (!offset || typeof offset !== 'object') return 0
  const { item_ix: index, offset_in_item: inset } = offset as Record<string, unknown>
  if (typeof index !== 'number' || !Number.isSafeInteger(index) || index < 0 ||
      typeof inset !== 'number' || !Number.isFinite(inset) || inset < 0) return 0
  return (index === 0 ? 0 : 32 + (index - 1) * 52) + inset
}

export function sidebarScrollPosition(storage: StorageAccess, scope: string, legacy?: unknown) {
  const key = 'goddard.one.sidebar-scroll.v1:' + encodeURIComponent(scope)
  let top = legacySidebarTop(legacy)
  try {
    const saved = storage.getItem(key)
    if (saved !== null && Number.isFinite(Number(saved)) && Number(saved) >= 0) top = Number(saved)
  } catch {}
  let timer: ReturnType<typeof setTimeout> | undefined
  function flush() {
    if (timer === undefined) return
    clearTimeout(timer)
    timer = undefined
    try {
      storage.setItem(key, String(top))
    } catch {
      // Keep the in-memory position when storage is unavailable.
    }
  }
  return {
    get top() { return top },
    record(value: number) {
      if (!Number.isFinite(value) || value < 0 || value === top) return
      top = value
      if (timer !== undefined) clearTimeout(timer)
      timer = setTimeout(flush, 150)
    },
    flush,
  }
}
