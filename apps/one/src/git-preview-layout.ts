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
