import type { ListRowBounds } from './list-viewport'

export type MarkerSlot = {
  visible: boolean
  composer: boolean
  reveal?: () => void
}

export function markerSlot(): MarkerSlot {
  return { visible: false, composer: false }
}

type Viewport = {
  top: number
  height: number
  range: { first: number; end: number }
  first: number
  content?: number
  frame?: ListRowBounds
}

// One places the 51px footer inside the assistant row. File changes can
// follow it, so the row bottom alone cannot locate the 18px marker strip.
export function markerBelowFold(index: number, view: Viewport, offset?: number) {
  const { height, top, range, first, frame } = view
  if (index < 0 || index < first) return false
  if (height <= 0 || range.end <= range.first) return
  if (view.content && top + height >= view.content - 0.5) return false
  if (index >= range.end) return true
  if (index < range.first || !frame || frame.height <= 0) return
  if (frame.y + frame.height <= top) return false
  if (frame.y >= top + height) return true
  if (offset === undefined || offset < 0 || offset + 18 > frame.height + 1) return
  return frame.y + offset + 18 > top + height
}

export function markerViewport() {
  type Binding = {
    slot: MarkerSlot
    turn: string
    index: number
    read: () => Viewport
    scroll: (index: number, y?: number) => void
    revealing: boolean
    reveal: () => void
  }
  let owner: Binding | undefined
  let measured: { index: number; offset: number; turn: string } | undefined
  function update() {
    if (!owner || owner.slot.reveal !== owner.reveal) return
    const { slot, index, turn, read, scroll } = owner
    const view = read()
    const offset = measured?.turn === turn && measured.index === index ? measured.offset : undefined
    const below = markerBelowFold(index, view, offset)
    if (below !== undefined && slot.visible !== below) slot.visible = below
    if (
      !owner.revealing ||
      !view.frame ||
      offset === undefined ||
      view.height <= 0 ||
      index < view.range.first ||
      index >= view.range.end ||
      offset + 51 > view.frame.height + 1
    )
      return
    // An unmounted row is first revealed by index. Correct the destination
    // once its actual footer is measured, including any trailing file list.
    owner.revealing = false
    const y = view.frame.y + offset
    if (y < view.top || y + 51 > view.top + view.height)
      scroll(index, Math.max(0, y + Math.min(view.height, 51) - view.height))
  }
  return {
    update,
    cancelReveal() {
      if (owner) owner.revealing = false
    },
    measure(turn: string, index: number, y: number) {
      if (!Number.isFinite(y) || y < 0) return
      measured = { turn, index, offset: y }
      update()
    },
    bind(
      turn: string,
      slot: MarkerSlot,
      index: number,
      read: () => Viewport,
      scroll: Binding['scroll'],
    ) {
      function reveal() {
        if (owner !== binding || !slot.visible || slot.reveal !== reveal) return
        binding.revealing = true
        update()
        if (binding.revealing) {
          const { range } = read()
          if (index < range.first || index >= range.end) measured = undefined
          scroll(index)
        }
      }
      const binding = { slot, turn, index, read, scroll, revealing: false, reveal }
      owner = binding
      slot.reveal = reveal
      update()
      return () => {
        if (owner === binding) owner = undefined
        if (slot.reveal === reveal) {
          slot.visible = false
          slot.reveal = undefined
        }
      }
    },
  }
}
