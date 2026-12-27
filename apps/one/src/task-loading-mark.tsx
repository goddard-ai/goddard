import { useContext, useEffect, useState } from 'react'
import { DesktopLanguage, desktopText } from './desktop-language'
import { GoddardMark } from './provider-mark'
import { taskMarkDelay } from './task-placeholder'
import styles from './task-loading-mark.style'

export function TaskLoadingMark({ started }: { started: number | null }) {
  const locale = useContext(DesktopLanguage)
  // Keyed by task visit. A parked scroll position can require latest, around,
  // then fallback reads while this same placeholder stays mounted.
  const [since] = useState(() => started ?? performance.now())
  const [revealed, setRevealed] = useState(() => taskMarkDelay(since, performance.now()) === 0)
  useEffect(() => {
    if (revealed) return
    const timer = setTimeout(() => setRevealed(true), taskMarkDelay(since, performance.now()))
    return () => clearTimeout(timer)
  }, [since, revealed])
  return (
    <div className={styles.root} role="status" aria-label={desktopText(locale, 'sessions.loading')}>
      {revealed && <GoddardMark className={styles.mark} />}
    </div>
  )
}
