export const TREE_MIN_WIDTH = 140
export const TREE_MAX_WIDTH = 360
export const TREE_DEFAULT_WIDTH = 184
const EDITOR_MIN_WIDTH = 140

export function treeWidthLimit(panelWidth: number): number {
  if (!Number.isFinite(panelWidth) || panelWidth <= 0) return TREE_MAX_WIDTH
  return Math.max(TREE_MIN_WIDTH, Math.min(TREE_MAX_WIDTH, panelWidth - EDITOR_MIN_WIDTH))
}

export function fittedTreeWidth(panelWidth: number, width: number): number {
  const maximum = treeWidthLimit(panelWidth)
  const requested = Number.isFinite(width) ? width : TREE_DEFAULT_WIDTH
  return Math.max(TREE_MIN_WIDTH, Math.min(maximum, requested))
}

/** Review shares the Files preference but reserves a wider column when space permits. */
export function reviewTreeBounds(panelWidth: number, width: number) {
  const minimum = fittedTreeWidth(panelWidth, 220)
  return {
    minimum,
    maximum: treeWidthLimit(panelWidth),
    width: Math.max(minimum, fittedTreeWidth(panelWidth, width)),
  }
}

export function treeResizeKey(key: string, width: number, minimum: number, maximum: number) {
  switch (key) {
    case 'ArrowLeft':
      return Math.min(maximum, width + 10)
    case 'ArrowRight':
      return Math.max(minimum, width - 10)
    case 'Home':
      return minimum
    case 'End':
      return maximum
    default:
      return null
  }
}
