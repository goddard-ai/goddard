import { useEffect, useRef, useState } from 'react'
import { useReducedMotion } from 'one'
import { workingLabel, type WorkingRow } from './transcript-tail'
import { ThinkingMark } from './thinking-mark'
import styles from './working-indicator.style'

// Keep an outgoing row mounted only for its own task's fade. A newly running
// turn immediately replaces it, even if the old timeout has not fired.
export function useWorkingIndicator(
  sessionId: string,
  active: WorkingRow | null,
  hasMoreAfter: boolean,
) {
  const reduced = useReducedMotion()
  const last = useRef<WorkingRow | null>(null)
  const [, retire] = useState(0)
  useEffect(() => {
    if (active || hasMoreAfter || reduced || last.current?.sessionId !== sessionId) {
      last.current = hasMoreAfter || reduced ? null : active
      return
    }
    const timer = setTimeout(() => {
      last.current = null
      retire((value) => value + 1)
    }, 300)
    return () => clearTimeout(timer)
  }, [active, sessionId, hasMoreAfter, reduced])
  if (hasMoreAfter) return null
  if (active) return active
  return !reduced && last.current?.sessionId === sessionId
    ? { ...last.current, fading: true }
    : null
}

export function WorkingIndicator({ row }: { row: WorkingRow }) {
  const [now, setNow] = useState(() => Math.floor(Date.now() / 1000))
  useEffect(() => {
    if (
      row.fading ||
      row.setup ||
      row.phase === 'background' ||
      (row.phase === 'sending' && row.waitUntil == null)
    )
      return
    let timer: ReturnType<typeof setTimeout>
    function tick() {
      const ms = Date.now()
      setNow(Math.floor(ms / 1000))
      if (row.waitUntil == null || performance.now() < row.waitUntil)
        timer = setTimeout(tick, 1000 - (ms % 1000))
    }
    tick()
    return () => clearTimeout(timer)
  }, [row.phase, row.fading, row.setup, row.waitUntil])
  return (
    <div className="transcript-activity">
      <div className={row.fading ? styles.fading : styles.row}>
        <ThinkingMark />
        <span>{workingLabel(row, now)}</span>
      </div>
    </div>
  )
}
