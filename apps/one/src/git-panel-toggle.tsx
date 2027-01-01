import type { WakuClient } from '@waku/client'
import type { LandingCatalog } from './landing-receipt'
import type { LandingOwner, LandingResolution } from './auto-resolve-landing'
import { GitActionIcon } from './git-action-icon'
import { gitHeaderHeight } from './git-panel-height'
import { Tooltip } from 'one/ui'
import { DesktopLanguage, desktopText } from './desktop-language'
import styles from './git-panel-toggle.style'
import type { PickerConflict } from './palette-sync'
import { taskPanelElement, type TaskPanel } from './task-panel'
import { useWorkspaceShortcutHint } from './desktop-shortcuts.macos'
import { createContext, useContext, type ReactNode } from 'react'

export const LandingTasks = createContext<(client: WakuClient) => LandingCatalog | undefined>(() => undefined)
export const CommitReminder = createContext<((owner: LandingOwner) => void) | undefined>(undefined)
export const AutoResolveLanding = createContext<((conflict: LandingResolution) => Promise<void>) | undefined>(undefined)
export const AutoResolveSync = createContext<((conflict: PickerConflict) => void) | undefined>(undefined)

export const PrepareSyncDraft = createContext<(
  recovery: PickerConflict,
  prompt: string,
  current: () => boolean,
  recheck: () => Promise<void>,
) => Promise<void>>(async () => { throw new Error('Could not open the checkout draft.') })

export const GitPanelEnabled = createContext(false)
export const GitPanelToggleEnabled = createContext(false)

function PanelToggle({ action, open, toggle, children }: {
  action: 'git' | 'right'
  open: boolean
  toggle: () => void
  children: ReactNode
}) {
  const locale = useContext(DesktopLanguage)
  const label = desktopText(locale, action === 'git' ? 'git_panel.toggle' : 'right_panel.toggle')
  const hint = useWorkspaceShortcutHint(action)
  return (
    <Tooltip.Root>
      <Tooltip.Trigger
        className={styles.toggle}
        aria-label={label}
        aria-expanded={open}
        onMouseDown={(event) => event.stopPropagation()}
        onClick={(event) => {
          event.stopPropagation()
          toggle()
        }}
      >
        {children}
      </Tooltip.Trigger>
      <Tooltip.Popup side="bottom" className={styles.tip}>
        {label}{hint && ' ' + hint}
      </Tooltip.Popup>
    </Tooltip.Root>
  )
}

export function GitPanelHeader({ terminal, toggle, children }: {
  children?: ReactNode
  terminal: boolean
  toggle: (panel: TaskPanel) => void
}) {
  const locale = useContext(DesktopLanguage)
  return (
    <header className={styles.header} style={{ height: gitHeaderHeight }}>
      {children ? <div className={styles.tabs}>{children}</div> : (
        <span className={styles.title}>
          <GitActionIcon name="branch" size={13} />
          <span>{desktopText(locale, 'git_panel.title')}</span>
        </span>
      )}
      {terminal
        ? <GitPanelToggle open toggle={() => toggle('git')} />
        : <TaskPanelToggles panel="git" toggle={panel => {
            if (panel === 'git') taskPanelElement()?.focus()
            else toggle(panel)
          }} />}
    </header>
  )
}

export function TaskPanelToggles({
  panel,
  toggle,
}: {
  panel: TaskPanel | null
  toggle: (panel: TaskPanel) => void
}) {
  return (
    <>
      <GitPanelToggle open={panel === 'git'} toggle={() => toggle('git')} />
      <PanelToggle action="right" open={panel === 'right'} toggle={() => toggle('right')}>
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
          <rect x="3" y="3" width="18" height="18" rx="2" />
          <path d="M15 3v18" />
        </svg>
      </PanelToggle>
    </>
  )
}

export function GitPanelToggle({ open, toggle }: { open: boolean; toggle: () => void }) {
  if (!useContext(GitPanelToggleEnabled)) return null
  return (
    <PanelToggle action="git" open={open} toggle={toggle}>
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
        <line x1="6" x2="6" y1="3" y2="15" />
        <circle cx="18" cy="6" r="3" />
        <circle cx="6" cy="18" r="3" />
        <path d="M18 9a9 9 0 0 1-9 9" />
      </svg>
    </PanelToggle>
  )
}
