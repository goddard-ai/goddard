import type { ThreadGoal } from '@waku/client'
import { Tooltip } from 'one/ui'
import { useEffect, useState } from 'react'
import { goalChipLabel } from './goal-command'
import { GoalIcon } from './goal-dialog'
import styles from './goal-chip.style'

export function GoalChip({
  goal,
  busy,
  open,
}: {
  goal: ThreadGoal
  busy: boolean
  open: () => void
}) {
  const ticking = busy && goal.status === 'active' && !goal.managedId && goal.tokenBudget == null
  const [elapsed, setElapsed] = useState(0)
  useEffect(() => {
    setElapsed(0)
    if (!ticking) return
    const start = performance.now()
    const timer = setInterval(
      () => setElapsed(Math.floor((performance.now() - start) / 1000)),
      1000,
    )
    return () => clearInterval(timer)
  }, [ticking, goal.objective, goal.timeUsedSeconds, goal.tokensUsed])
  const label = goalChipLabel(goal, ticking ? elapsed : 0)
  return (
    <Tooltip.Root>
      <Tooltip.Trigger
        className={styles.chip}
        data-status={goal.status}
        aria-label={label + ' — ' + goal.objective}
        onClick={open}
      >
        <GoalIcon name="target" size={10.5} />
        <span className={styles.label}>{label}</span>
      </Tooltip.Trigger>
      <Tooltip.Popup className={styles.tooltip} side="top" sideOffset={6}>
        {goal.objective}
      </Tooltip.Popup>
    </Tooltip.Root>
  )
}
