import { useContext, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { DesktopSidePanelLayout } from './desktop-side-panel'
import { fitGitTop, gitTopLimit, gitTopMinimum, resizeGitTop } from './git-panel-height'
import styles from './git-panel-top.style'

export function GitPanelTop({ children, overview }: { children: ReactNode; overview: boolean }) {
  const layout = useContext(DesktopSidePanelLayout)
  const top = useRef<HTMLDivElement>(null)
  const [limit, setLimit] = useState(gitTopLimit(0))
  const [draft, setDraft] = useState<number | null>(null)
  const [fallback, setFallback] = useState(280)
  const drag = useRef<{ id: number; y: number; initial: number; height: number } | null>(null)
  const height = fitGitTop(draft ?? layout?.gitTopHeight ?? fallback, limit)
  useLayoutEffect(() => {
    const parent = top.current?.parentElement
    if (!parent) return
    const measure = () => setLimit(gitTopLimit(parent.clientHeight))
    const observer = new ResizeObserver(measure)
    observer.observe(parent)
    measure()
    return () => observer.disconnect()
  }, [])

  function commit(next: number) {
    if (layout) layout.setGitTopHeight(next)
    else setFallback(next)
  }

  function end(id: number, save: boolean) {
    const current = drag.current
    if (current?.id !== id) return
    drag.current = null
    setDraft(null)
    if (save && current.initial !== current.height) commit(fitGitTop(current.height, limit))
  }

  return (
    <div ref={top} className={styles.top} style={{ height }}>
      <div
        className={styles.scroll}
        style={overview ? { display: 'flex', flexDirection: 'column' } : undefined}
      >
        {children}
      </div>
      <div
        role="separator"
        aria-orientation="horizontal"
        aria-label="Resize Git changes and commits"
        aria-valuemin={gitTopMinimum}
        aria-valuemax={limit}
        aria-valuenow={height}
        tabIndex={0}
        className={styles.divider}
        onPointerDown={(event) => {
          if (event.button !== 0 || drag.current || limit === gitTopMinimum) return
          event.preventDefault()
          drag.current = { id: event.pointerId, y: event.clientY, initial: height, height }
          event.currentTarget.setPointerCapture(event.pointerId)
        }}
        onPointerMove={(event) => {
          const current = drag.current
          if (current?.id !== event.pointerId) return
          current.height = Math.max(
            gitTopMinimum,
            Math.min(limit, current.initial + event.clientY - current.y),
          )
          setDraft(current.height)
        }}
        onPointerUp={(event) => end(event.pointerId, true)}
        onPointerCancel={(event) => end(event.pointerId, false)}
        onLostPointerCapture={(event) => end(event.pointerId, false)}
        onKeyDown={(event) => {
          if (drag.current || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey)
            return
          const next = resizeGitTop(event.key, height, limit)
          if (next === null) return
          event.preventDefault()
          event.stopPropagation()
          if (next !== height) commit(next)
        }}
      >
        <div className={styles.line} />
      </div>
    </div>
  )
}
