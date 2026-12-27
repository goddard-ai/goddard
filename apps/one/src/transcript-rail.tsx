import type { Message, TranscriptWindow } from '@waku/client'
import type { VirtualListHandle } from 'one'
import { VirtualList } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { proxy, useSnapshot } from 'onyxia/valtio'
import { memo, useEffect, useMemo, useRef, useState } from 'react'
import type { PresentedRow } from './transcript-tail'
import {
  activeTick,
  previewTop,
  promptPreview,
  railLayout,
  railMinWidth,
  tickDestination,
  railTurns,
  revealTick,
  snippet,
  tickHeight,
  tickWidth,
  type RailTurn,
} from './transcript-rail-model'
import styles from './transcript-rail.style'

const turnKey = (turn: RailTurn) => turn.id
const Tick = createButton(() => styles.button)
export function railViewport(tail: boolean) {
  return proxy({ width: 0, height: 0, content: 0, offset: 0, first: 0, tail })
}

type Props = {
  viewport: ReturnType<typeof railViewport>
  rows: readonly PresentedRow[]
  messages?: readonly Message[]
  page?: TranscriptWindow
  turns: readonly { id: string; status: string }[]
  activate: (turn: RailTurn) => void
}

export function TranscriptRail({ viewport, rows, messages, page, turns, activate }: Props) {
  const { width, height, content, first, tail } = useSnapshot(viewport)
  const eligible =
    width >= railMinWidth &&
    height > 0 &&
    (content > height + 0.5 || !!page?.hasMoreBefore || !!page?.hasMoreAfter)
  const model = useMemo(
    () =>
      eligible
        ? railTurns(
            rows,
            messages,
            page,
            new Set(turns.filter((turn) => turn.status === 'running').map((turn) => turn.id)),
          )
        : null,
    [eligible, rows, messages, page, turns],
  )
  const count = model?.turns.length ?? 0
  const layout = useMemo(
    () => railLayout(width, height, count, eligible),
    [width, height, count, eligible],
  )
  if (!model || !layout) return null
  return (
    <RailList
      turns={model.turns}
      layout={layout}
      viewport={height}
      active={activeTick(model, first, tail && !page?.hasMoreAfter)}
      activate={activate}
    />
  )
}

const RailList = memo(function RailList({
  turns,
  layout,
  viewport,
  active,
  activate,
}: {
  turns: RailTurn[]
  layout: NonNullable<ReturnType<typeof railLayout>>
  viewport: number
  active?: number
  activate: Props['activate']
}) {
  const list = useRef<VirtualListHandle>(null)
  const buttons = useRef(new Map<string, HTMLButtonElement>())
  const pending = useRef<string | null>(null)
  const pointer = useRef(false)
  const [hover, setHover] = useState<string | null>(null)
  const [focus, setFocus] = useState<string | null>(null)
  const [offset, setOffset] = useState(0)
  const top = useRef(0)
  const indexes = useMemo(() => new Map(turns.map((turn, index) => [turn.id, index])), [turns])
  const emphasized = indexes.get(hover ?? focus ?? '')
  const preview = emphasized === undefined ? undefined : turns[emphasized]
  function reveal(index: number) {
    const y = revealTick(index, top.current, layout.height)
    if (y !== top.current) list.current?.scrollTo({ y, animated: false })
  }
  useEffect(() => {
    if (active !== undefined) reveal(active)
  }, [active, turns.length, layout.height])
  function move(index: number) {
    const id = turns[index]!.id
    pointer.current = false
    reveal(index)
    const button = buttons.current.get(id)
    pending.current = button ? null : id
    button?.focus()
  }

  return (
    <>
      <div
        className={styles.rail}
        style={{ height: layout.height, top: layout.top }}
        role="group"
        aria-label="Conversation turns"
        onWheel={(event) => event.stopPropagation()}
        onPointerLeave={() => setHover(null)}
      >
        <VirtualList
          ref={list}
          items={turns}
          itemKey={turnKey}
          estimatedRowHeight={tickHeight}
          showsScrollIndicator={false}
          bounces={false}
          style={{ flex: 1, minHeight: 0 }}
          onScrollOffsetChange={(y) => {
            top.current = y
            setOffset(y)
          }}
          renderItem={(turn, index) => (
            <Tick
              type="button"
              aria-current={index === active ? 'step' : undefined}
              aria-label={`Turn ${index + 1} of ${turns.length}: ${promptPreview(turn)}`}
              ref={(button) => {
                if (!button) buttons.current.delete(turn.id)
                else {
                  buttons.current.set(turn.id, button)
                  if (pending.current === turn.id) {
                    pending.current = null
                    button.focus()
                  }
                }
              }}
              onPointerEnter={() => setHover(turn.id)}
              onPointerLeave={() => setHover((current) => (current === turn.id ? null : current))}
              onPointerDown={() => {
                pointer.current = true
                pending.current = null
                setFocus(null)
              }}
              onPointerUp={() => {
                pointer.current = false
              }}
              onFocus={() => {
                if (!pointer.current) setFocus(turn.id)
                pointer.current = false
              }}
              onBlur={() => setFocus((current) => (current === turn.id ? null : current))}
              onClick={() => activate(turn)}
              onKeyDown={(event) => {
                const target = tickDestination(event.key, index, turns.length)
                if (target === null) return
                event.preventDefault()
                event.stopPropagation()
                setHover(null)
                move(target)
              }}
            >
              <span className={styles.hit}>
                <span
                  className={styles.tick}
                  data-prominent={index === active || index === emphasized ? 'true' : 'false'}
                  style={{ width: tickWidth(index, emphasized) }}
                />
              </span>
            </Tick>
          )}
        />
        {offset > 0.5 && <div className={styles.top} />}
        {layout.max - offset > 0.5 && <div className={styles.bottom} />}
      </div>
      {preview && emphasized !== undefined && (
        <div
          className={styles.preview}
          style={{ top: previewTop(emphasized, layout.top, offset, viewport) }}
          role="tooltip"
        >
          <div className={styles.prompt}>{promptPreview(preview)}</div>
          {preview.response && (
            <div className={styles.response}>{snippet(preview.response, 240)}</div>
          )}
        </div>
      )}
    </>
  )
})
