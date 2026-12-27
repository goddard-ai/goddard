import type { WakuClient } from '@waku/client'
import type { LandingCatalog } from './landing-receipt'
import type { LandingOwner, LandingResolution } from './auto-resolve-landing'
import { Tooltip } from 'one/ui'
import styles from './git-panel-toggle.style'
import type { PickerConflict } from './palette-sync'
import type { TaskPanel } from './task-panel'
import { panelShortcutHint } from './terminal-shortcuts'
import { desktopTerminalShortcuts } from './desktop-shortcuts.macos'
import { createContext, useContext, useEffect, useState } from 'react'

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

export function TaskPanelToggles({
  panel,
  toggle,
}: {
  panel: TaskPanel | null
  toggle: (panel: TaskPanel) => void
}) {
  const [hint, setHint] = useState<string>()
  useEffect(() => setHint(panelShortcutHint(desktopTerminalShortcuts(), 'right')), [])
  return (
    <>
      <GitPanelToggle open={panel === 'git'} toggle={() => toggle('git')} />
      <Tooltip.Root>
        <Tooltip.Trigger
          className={styles.toggle}
          aria-label="Toggle right panel"
          aria-expanded={panel === 'right'}
          onClick={() => toggle('right')}
        >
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
        </Tooltip.Trigger>
        <Tooltip.Popup side="bottom" className={styles.tip}>
          Toggle right panel{hint && ' ' + hint}
        </Tooltip.Popup>
      </Tooltip.Root>
    </>
  )
}

function GitPanelToggle({ open, toggle }: { open: boolean; toggle: () => void }) {
  if (!useContext(GitPanelEnabled)) return null
  return (
    <button type="button" aria-label="Git" aria-expanded={open} onClick={toggle}>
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
    </button>
  )
}
