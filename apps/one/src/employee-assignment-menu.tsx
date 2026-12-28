import { useContext, useState } from 'react'
import { Popover, Tooltip } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { DesktopLanguage, desktopText } from './desktop-language'
import { accessSummary, type Assignment } from './employee-assignment'
import { AccessIcon } from './workspace-keyboard-picker'
import toolbar from './git-panel-toggle.style'
import styles from './employee-assignment-menu.style'

const PlanLink = createButton(() => styles.link)

export function EmployeeAssignmentMenu({
  assignment,
  openPlan,
}: {
  assignment: Assignment
  openPlan: (id: string) => void
}) {
  const [open, setOpen] = useState(false)
  const locale = useContext(DesktopLanguage)
  const label = desktopText(locale, 'boss.assignment')
  const { plan, persona } = assignment
  const access = accessSummary(locale, assignment)
  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Tooltip.Root>
        <Tooltip.Trigger render={<Popover.Trigger className={styles.trigger} aria-label={label} />}>
          <svg aria-hidden="true" width="14" height="14" viewBox="0 0 24 24" fill="currentColor">
            <circle cx="12" cy="5" r="2" />
            <circle cx="12" cy="12" r="2" />
            <circle cx="12" cy="19" r="2" />
          </svg>
        </Tooltip.Trigger>
        <Tooltip.Popup className={toolbar.tip} side="bottom">
          {label}
        </Tooltip.Popup>
      </Tooltip.Root>
      {open && (
        <Popover.Popup
          className={styles.card}
          side="bottom"
          align="end"
          sideOffset={6}
          aria-label={label}
        >
          <div className={styles.content}>
            {plan && (
              <div className={styles.row}>
                <div className={styles.label}>
                  <svg
                    aria-hidden="true"
                    width="13"
                    height="13"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="2"
                    strokeLinejoin="round"
                  >
                    <path d="M3 6l6-3 6 3 6-3v15l-6 3-6-3-6 3ZM9 3v15M15 6v15" />
                  </svg>
                  {desktopText(locale, 'boss.assignment_plan')}
                </div>
                <PlanLink
                  type="button"
                  onClick={() => {
                    setOpen(false)
                    openPlan(plan.sessionId)
                  }}
                >
                  {plan.title}
                </PlanLink>
              </div>
            )}
            {persona && (
              <div className={styles.row}>
                <div className={styles.label}>
                  <svg
                    aria-hidden="true"
                    width="13"
                    height="13"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="2"
                    strokeLinecap="round"
                  >
                    <circle cx="12" cy="8" r="5" />
                    <path d="M20 21a8 8 0 0 0-16 0" />
                  </svg>
                  {desktopText(locale, 'boss.assignment_persona')}
                </div>
                <span>{persona}</span>
              </div>
            )}
            {access && (
              <div className={styles.row}>
                <div className={styles.label}>
                  <AccessIcon icon="key-round" size={13} />
                  {desktopText(locale, 'boss.assignment_access')}
                </div>
                <span>{access}</span>
              </div>
            )}
          </div>
        </Popover.Popup>
      )}
    </Popover.Root>
  )
}
