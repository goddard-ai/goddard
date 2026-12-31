import { createContext, useContext, useEffect, useState, type ReactNode } from 'react'
import styles from './fps-counter.style'

const FrameRate = createContext<number | null>(null)

// Task and commit headers can stay mounted together. Share one frame loop
// per workspace and publish only the completed sample to header consumers.
export function FrameRateProvider({
  enabled,
  children,
}: {
  enabled: boolean
  children: ReactNode
}) {
  const [fps, setFps] = useState(0)
  useEffect(() => {
    if (!enabled) return
    let start = performance.now()
    let count = 0
    function tick(now: number) {
      count++
      if (now - start >= 1000) {
        setFps(count)
        count = 0
        start = now
      }
      frame = requestAnimationFrame(tick)
    }
    let frame = requestAnimationFrame(tick)
    return () => cancelAnimationFrame(frame)
  }, [enabled])

  return <FrameRate.Provider value={enabled ? fps : null}>{children}</FrameRate.Provider>
}

export function FpsCounter() {
  const fps = useContext(FrameRate)
  if (fps === null) return null
  const tone = fps === 0 ? 'idle' : fps >= 55 ? 'success' : fps >= 30 ? 'warning' : 'danger'
  return (
    <span className={styles.counter}>
      <span className={styles.dot} data-tone={tone} aria-hidden="true" />
      {fps} FPS
    </span>
  )
}
