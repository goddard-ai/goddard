import { createButton } from 'onyxia/pandacss'
import { Tooltip } from 'one/ui'
import { useContext, useLayoutEffect, useRef, useState } from 'react'
import { DesktopLanguage, desktopText } from './desktop-language'
import { KeyboardMenuPopup } from './git-row-menu'
import { openProjectInApp, useWorkspaceOpenApps, type WorkspaceOpenApp } from './workspace-open-in.macos'
import toolbar from './git-panel-toggle.style'
import styles from './project-open-in.style'

const Choose = createButton(() => styles.choose)
const Primary = createButton(() => styles.primary)

export function ProjectOpenIn({ path, onError }: { path: string; onError: (message: string) => void }) {
  const locale = useContext(DesktopLanguage)
  const { apps, preferred } = useWorkspaceOpenApps(true)
  const [anchor, setAnchor] = useState<HTMLElement | null>(null)
  const active = useRef(false)
  useLayoutEffect(() => {
    active.current = true
    return () => { active.current = false }
  }, [])
  if (!preferred) return null
  const label = desktopText(locale, 'open_in.open', { app: preferred.label })
  const choose = desktopText(locale, 'open_in.choose')
  function open(app: WorkspaceOpenApp) {
    if (!active.current) return
    void openProjectInApp(path, app).catch(() => {
      if (active.current) onError('Could not open the project in ' + app.label + '.')
    })
  }
  return (
    <div className={styles.group}>
      <Tooltip.Root>
        <Tooltip.Trigger render={<Primary type="button" aria-label={label} onClick={() => open(preferred)} />}>
          <img className={styles.icon} src={preferred.icon} alt="" />
        </Tooltip.Trigger>
        <Tooltip.Popup className={toolbar.tip} side="bottom">{label}</Tooltip.Popup>
      </Tooltip.Root>
      <Tooltip.Root>
        <Tooltip.Trigger render={
          <Choose
            type="button"
            aria-haspopup="menu"
            aria-expanded={!!anchor}
            aria-label={choose}
            onClick={event => setAnchor(anchor ? null : event.currentTarget)}
            onKeyDown={event => {
              if (event.nativeEvent.isComposing || event.key !== 'ArrowDown') return
              event.preventDefault()
              event.stopPropagation()
              setAnchor(event.currentTarget)
            }}
          />
        }>
          <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor"
            strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
            <path d="m6 9 6 6 6-6" />
          </svg>
        </Tooltip.Trigger>
        <Tooltip.Popup className={toolbar.tip} side="bottom">{choose}</Tooltip.Popup>
      </Tooltip.Root>
      {anchor && (
        <KeyboardMenuPopup
          anchor={anchor}
          label={choose}
          align="end"
          actions={apps.map(app => ({
            label: app.label,
            checked: app.id === preferred.id,
            icon: <img className={styles.menuIcon} src={app.icon} alt="" />,
            run: () => open(app),
          }))}
          close={restore => {
            setAnchor(null)
            if (restore && active.current) anchor.focus()
          }}
        />
      )}
    </div>
  )
}
