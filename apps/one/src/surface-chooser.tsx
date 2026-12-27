import { createContext, useContext } from 'react'
import { Menu } from 'one/ui'
import home from './desktop-home.style'
import { createButton } from 'onyxia/pandacss'
import { DesktopSidePanel } from './desktop-side-panel'
import { panelChoices, type PanelChoice } from './task-panel'
import styles from './surface-chooser.style'

const Card = createButton(styles.card)
const paths = {
  browser: 'M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0M3 12h18M12 3q-8 9 0 18 8-9 0-18',
  terminal: 'm4 5 7 7-7 7m9 0h7',
  files: 'M3 6a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z',
  review:
    'M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8zM14 2v6h6M8 12h6m-3-3v6m-3 3h6',
}
export const SurfaceActions = createContext<{
  choices: ReturnType<typeof panelChoices>
  choose: (id: PanelChoice) => void
} | null>(null)

export function SurfaceMenu() {
  const actions = useContext(SurfaceActions)
  if (!actions) return null
  return (
    <Menu.Root>
      <Menu.Trigger aria-label="Add panel tab" className={styles.add}>
        <svg
          width="14"
          height="14"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          aria-hidden="true"
        >
          <path d="M12 5v14M5 12h14" />
        </svg>
      </Menu.Trigger>
      <Menu.Popup className={home.taskMenu}>
        {actions.choices.map(({ id, label }) => (
          <Menu.Item key={id} className={home.taskMenuItem} onClick={() => actions.choose(id)}>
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
              <path d={paths[id]} />
            </svg>
            {label}
          </Menu.Item>
        ))}
      </Menu.Popup>
    </Menu.Root>
  )
}

export function SurfaceChooser() {
  const actions = useContext(SurfaceActions)
  if (!actions) return null
  const { choices, choose } = actions
  return (
    <DesktopSidePanel aria-label="Open a surface" tabIndex={-1} className={styles.panel}>
      <div className={styles.content}>
        <span className={styles.heading}>Open a surface</span>
        <span className={styles.subtitle}>Choose what to show in the right panel</span>
        {[0, 2].map(
          (start) =>
            start < choices.length && (
              <div className={styles.row} key={start}>
                {choices.slice(start, start + 2).map(({ id, label, description }) => (
                  <Card key={id} type="button" onClick={() => choose(id)}>
                    <svg
                      width="18"
                      height="18"
                      viewBox="0 0 24 24"
                      fill="none"
                      stroke="currentColor"
                      strokeWidth="2"
                      strokeLinecap="round"
                      strokeLinejoin="round"
                      aria-hidden="true"
                    >
                      <path d={paths[id]} />
                    </svg>
                    <span className={styles.label}>{label}</span>
                    <span className={styles.description}>{description}</span>
                  </Card>
                ))}
              </div>
            ),
        )}
      </div>
    </DesktopSidePanel>
  )
}
