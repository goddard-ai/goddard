import { useContext, useState } from 'react'
import { Popover, Tooltip } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { DesktopLanguage, desktopText } from './desktop-language'
import { SenderAvatar } from './message-source'
import type { EmployeeRoute } from './employee-route'
import toolbar from './git-panel-toggle.style'
import styles from './employee-destination.style'

const Option = createButton(() => styles.option)

export function EmployeeDestination({
  route,
  disabled,
}: {
  route: EmployeeRoute
  disabled: boolean
}) {
  const [open, setOpen] = useState(false)
  const locale = useContext(DesktopLanguage)
  const target = route.direct ? route.employee : route.boss
  const hint = desktopText(locale, 'boss.command_hint', { name: target.name })
  const title = desktopText(locale, 'boss.command_send_to')
  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Tooltip.Root>
        <Tooltip.Trigger
          render={
            <Popover.Trigger disabled={disabled} className={styles.trigger} aria-label={hint} />
          }
        >
          <SenderAvatar identity={target} key={target.id} />
          <span className={styles.name}>{target.name}</span>
          <svg
            width="10.5"
            height="10.5"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d="m6 9 6 6 6-6" />
          </svg>
        </Tooltip.Trigger>
        <Tooltip.Popup className={toolbar.tip} side="top">
          {hint}
        </Tooltip.Popup>
      </Tooltip.Root>
      {open && (
        <Popover.Popup side="top" align="start" className={styles.menu} aria-label={title}>
          <div className={styles.heading}>{title}</div>
          {[route.boss, route.employee].map((identity, index) => {
            const direct = index === 1
            return (
              <Option
                key={identity.id}
                disabled={disabled}
                aria-pressed={direct === route.direct}
                onClick={() => {
                  route.choose(direct)
                  setOpen(false)
                }}
              >
                <SenderAvatar identity={identity} />
                <span className={styles.labels}>
                  <span className={styles.name}>{identity.name}</span>
                  <span className={styles.detail}>
                    {desktopText(
                      locale,
                      direct ? 'boss.command_target_employee' : 'boss.command_target_boss',
                    )}
                  </span>
                </span>
                {route.direct === direct && (
                  <svg
                    width="14"
                    height="14"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="2"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    aria-hidden="true"
                  >
                    <path d="M20 6 9 17l-5-5" />
                  </svg>
                )}
              </Option>
            )
          })}
        </Popover.Popup>
      )}
    </Popover.Root>
  )
}
