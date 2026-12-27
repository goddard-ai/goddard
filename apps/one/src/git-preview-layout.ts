type Bounds = { left: number; width: number; top: number; bottom: number }

export const previewRowLimit = 400

/** A turn preview sits inside the transcript row. A Git panel preview
 * extends to its left. Both overlap their anchor by two pixels. */
export function previewLayout(
  row: Bounds,
  viewport: { width: number; height: number },
  panel?: Pick<Bounds, 'left' | 'width'>,
) {
  const margin = panel ? 12 : 8
  const available = Math.max(0, viewport.width - margin * 2)
  const width = Math.min(
    available,
    panel
      ? Math.min(560, Math.max(240, viewport.width - panel.width - 24))
      : Math.max(0, row.width - 60),
  )
  const left = Math.max(
    margin,
    Math.min(viewport.width - margin - width, panel ? panel.left - width + 2 : row.left + 30),
  )
  const header = panel ? 30 : 32
  const turnHeight = (viewport.height - 2 * margin - 31) / 2 + 2
  const above = row.top + 2 - margin
  const below = viewport.height - margin - row.bottom + 2
  const maxBody = Math.min(
    360,
    Math.max(72, (panel ? Math.max(above, below) : turnHeight) - header - 2),
  )
  const edge =
    above >= maxBody + header + 2 || above >= below
      ? { bottom: viewport.height - row.top - 2 }
      : { top: row.bottom - 2 }
  return { position: { left, width, ...edge }, maxBody }
}

export function quietDelay(lastScroll: number | undefined, now: number) {
  return lastScroll === undefined ? 0 : Math.max(0, Math.min(400, 400 - (now - lastScroll)))
}

// Rust measures a panel-wide floating surface with 8px horizontal padding.
// Prefer below-left, flip to the roomier edge, then shift inside the window.
export function commitCardPlacement(
  row: Bounds,
  panelWidth: number,
  viewport: { width: number; height: number },
  cardHeight: number,
) {
  const margin = 8
  const gap = 4
  const width = Math.min(panelWidth, Math.max(0, viewport.width - 2 * margin))
  const other = row.left + row.width - width
  const overflow = (x: number) =>
    Math.max(0, margin - x) + Math.max(0, x + width + margin - viewport.width)
  const x = overflow(row.left) <= overflow(other) ? row.left : other
  const above = Math.max(0, row.top - gap - margin)
  const below = Math.max(0, viewport.height - row.bottom - gap - margin)
  const y = cardHeight > below && above > below ? row.top - gap - cardHeight : row.bottom + gap
  const shift = (value: number, max: number) => Math.round(Math.max(margin, Math.min(value, max)))
  return {
    left: shift(x, viewport.width - margin - width) + 8,
    width: Math.max(0, width - 16),
    top: shift(y, viewport.height - margin - cardHeight),
  }
}
