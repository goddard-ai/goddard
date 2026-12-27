let nextWindow = 0

export type Preview = {
  instance: number
  frame: number
  windowId: number
  appName: string
  phase: 'running' | 'failed' | 'awaitingApproval'
  source?: string
}

export function updatePreviews(cards: Preview[], payload: unknown, dismissed: Set<number>) {
  if (!payload || typeof payload !== 'object') return cards
  const { target, visible, phase, imageUrl } = payload as Record<string, unknown>
  if (
    visible !== true ||
    !target ||
    typeof target !== 'object' ||
    (phase !== 'running' && phase !== 'failed' && phase !== 'awaitingApproval')
  )
    return cards
  const { windowId, appName } = target as Record<string, unknown>
  if (
    typeof windowId !== 'number' ||
    !Number.isSafeInteger(windowId) ||
    windowId < 0 ||
    typeof appName !== 'string' ||
    dismissed.has(windowId)
  )
    return cards
  // Never let a remote runtime make the desktop fetch an external URL.
  const prefix = 'data:image/png;base64,'
  const previous = cards.find((card) => card.windowId === windowId)
  const source =
    typeof imageUrl === 'string' && imageUrl.startsWith(prefix) && imageUrl.length > prefix.length
      ? imageUrl
      : previous?.source
  const next: Preview = {
    instance: previous?.instance ?? ++nextWindow,
    frame: (previous?.frame ?? 0) + Number(previous?.source !== source),
    windowId,
    appName,
    phase,
    source,
  }
  return [...cards.filter((card) => card !== previous), next]
}

export type Point = { x: number; y: number }
export function previewPosition(count: number, viewport: Point, panel: number, moved?: Point) {
  const width = 304 + 14 * (count - 1)
  const height = 172 + 24 * (count - 1)
  const clamp = (value: number, limit: number) => Math.max(8, Math.min(value, limit - 8))
  return {
    x: clamp(moved?.x ?? viewport.x - panel - 16 - width, viewport.x - width),
    y: clamp(moved?.y ?? viewport.y - 82 - height, viewport.y - height),
  }
}
