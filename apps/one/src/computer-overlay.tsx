import { Tooltip } from 'one/ui'
import { useSnapshot } from 'onyxia/valtio'
import { useEffect, useRef, useState } from 'react'
import type { createLiveRuntimeStore } from './live-runtime-store'
import { previewPosition, type Point } from './computer-preview'
import styles from './computer-overlay.style'

type Props = {
  runtime: ReturnType<typeof createLiveRuntimeStore>
  taskId?: string | null
  panel: number
  focusComposer(): void
}
const viewport = () => ({ x: window.innerWidth, y: window.innerHeight })

export function ComputerOverlay({ runtime, taskId, panel, focusComposer }: Props) {
  const state = useSnapshot(runtime)
  const cards =
    taskId && state.taskId === taskId
      ? state.previews.filter((c) => c.phase !== 'awaitingApproval')
      : []
  const [size, setSize] = useState(viewport)
  const [moved, move] = useState<Point>()
  const drag = useRef<(Point & { id: number }) | null>(null)
  const visible = cards.length > 0
  useEffect(() => {
    if (!visible) return
    const measure = () => setSize(viewport())
    measure()
    window.addEventListener('resize', measure)
    return () => window.removeEventListener('resize', measure)
  }, [visible])
  if (!visible) return null
  const position = previewPosition(cards.length, size, panel, moved)
  function place(x: number, y: number) {
    move(previewPosition(cards.length, size, panel, { x, y }))
  }
  return (
    <>
      {cards.map((card, index) => (
        <div
          key={card.instance}
          className={styles.card}
          tabIndex={0}
          aria-label={card.appName}
          data-top={index === cards.length - 1 ? 'true' : undefined}
          style={{ left: position.x + 14 * index, top: position.y + 24 * index }}
          onPointerDown={(event) => {
            if (event.button !== 0) return
            event.stopPropagation()
            event.currentTarget.focus()
            event.currentTarget.setPointerCapture(event.pointerId)
            drag.current = {
              x: event.clientX - position.x,
              y: event.clientY - position.y,
              id: event.pointerId,
            }
          }}
          onPointerMove={(event) => {
            const offset = drag.current
            if (offset && offset.id === event.pointerId)
              place(event.clientX - offset.x, event.clientY - offset.y)
          }}
          onPointerUp={() => {
            drag.current = null
          }}
          onPointerCancel={() => {
            drag.current = null
          }}
          onLostPointerCapture={() => {
            drag.current = null
          }}
          onClick={(event) => {
            event.stopPropagation()
            runtime.selectPreview(card, false)
          }}
          onKeyDown={(event) => {
            if (event.target !== event.currentTarget) return
            const step = event.shiftKey ? 40 : 10
            const { x, y } = position
            switch (event.key) {
              case 'ArrowLeft':
                place(x - step, y)
                break
              case 'ArrowRight':
                place(x + step, y)
                break
              case 'ArrowUp':
                place(x, y - step)
                break
              case 'ArrowDown':
                place(x, y + step)
                break
              case 'Enter':
              case ' ':
                runtime.selectPreview(card, false)
                break
              default:
                return
            }
            event.preventDefault()
            event.stopPropagation()
          }}
        >
          <Frame source={card.source} frame={card.frame} />
          <div className={styles.controls}>
            <Tooltip.Root>
              <Tooltip.Trigger
                className={styles.close}
                aria-label="Close"
                onPointerDown={(event) => event.stopPropagation()}
                onClick={(event) => {
                  event.stopPropagation()
                  runtime.selectPreview(card, true)
                  focusComposer()
                }}
              >
                <svg
                  width="11"
                  height="11"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  strokeLinecap="round"
                  aria-hidden="true"
                >
                  <path d="m6 6 12 12M18 6 6 18" />
                </svg>
              </Tooltip.Trigger>
              <Tooltip.Popup className={styles.tooltip} side="bottom" sideOffset={6}>
                Close
              </Tooltip.Popup>
            </Tooltip.Root>
            <span className={styles.label}>{card.appName}</span>
          </div>
        </div>
      ))}
    </>
  )
}

// Keep the last decoded frame while the next one loads. A replaced candidate
// must never paint over the current frame or resurrect a dismissed window.
function Frame({ source, frame }: { source?: string; frame: number }) {
  const [loaded, setLoaded] = useState<{ source: string; frame: number }>()
  const current = useRef(frame)
  current.current = frame
  const images = loaded ? [loaded] : []
  if (source && loaded?.source !== source) images.push({ source, frame })
  return (
    <div className={styles.frame}>
      {!loaded && 'Preparing preview…'}
      {images.map((image) => (
        <img
          key={image.frame}
          src={image.source}
          alt=""
          style={{ opacity: image === loaded ? 1 : 0 }}
          onLoad={() => {
            if (current.current === image.frame && loaded !== image) setLoaded(image)
          }}
        />
      ))}
    </div>
  )
}
