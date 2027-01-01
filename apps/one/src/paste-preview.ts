// Match Rust str::trim and chars().take(200). A Unicode scalar occupies at
// most two UTF-16 units. Never allocate an array for the full attachment.
export function pastePreview(text: string) {
  const start = text.search(/[^\p{White_Space}]/u)
  if (start < 0) return ''
  const head = Array.from(text.slice(start, start + 402))
  const prefix = head.slice(0, 200).join('')
  if (head.length > 200 && /[^\p{White_Space}]/u.test(text.slice(start + prefix.length)))
    return prefix + '…'
  return prefix.replace(/\p{White_Space}+$/u, '')
}

export type PasteHover = { text: string; x: number; y: number }

export function pastePreviewPosition(
  point: Pick<PasteHover, 'x' | 'y'>,
  size: { width: number; height: number },
  viewport: { innerWidth: number; innerHeight: number },
) {
  const below = point.y + 4
  return {
    left: Math.max(8, Math.min(point.x + 2, viewport.innerWidth - size.width - 8)),
    top:
      below + size.height + 8 <= viewport.innerHeight
        ? below
        : Math.max(8, point.y - size.height - 4),
  }
}
