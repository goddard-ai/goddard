import type { WakuClient, WorkingTreeEntry } from '@waku/client'
import { useEffect, useLayoutEffect, useRef, useState, type ReactElement } from 'react'
import { One } from 'one'
import { ContextMenu } from 'one/ui'
import { readWorkspaceFileForCopy } from './workspace-tree-actions-core'
import { revealWorkspacePath, saveWorkspacePathAs } from './workspace-tree-actions.macos'
import {
  detectWorkspaceOpenApps,
  openWorkspacePathInApp,
  type WorkspaceOpenApp,
} from './workspace-open-in.macos'
import styles from './workspace-menu.style'

type MenuEntry = Pick<WorkingTreeEntry, 'absolutePath' | 'relativePath' | 'isDir' | 'name'>
export function useWorkspaceMenu(
  client: WakuClient,
  root: string,
  local: boolean,
  deferApps = false,
) {
  const [actionMessage, setActionMessage] = useState<string | null>(null)
  const [openApps, setOpenApps] = useState<{
    apps: WorkspaceOpenApp[]
    preferred?: WorkspaceOpenApp
  }>({ apps: [] })
  const actionGeneration = useRef(0)
  const [requestedApps, setRequestedApps] = useState(!deferApps)
  useEffect(() => {
    if (!local || !requestedApps) return
    try {
      setOpenApps(detectWorkspaceOpenApps())
    } catch {
      setOpenApps({ apps: [] })
    }
  }, [local, requestedApps])
  useLayoutEffect(() => {
    const unsubscribe = client.subscribeConnectionState((state) => {
      if (state !== 'connected') actionGeneration.current++
    })
    return () => {
      unsubscribe()
      actionGeneration.current++
    }
  }, [client, root, local])
  useEffect(() => {
    if (!actionMessage) return
    const timer = setTimeout(() => setActionMessage(null), 2000)
    return () => clearTimeout(timer)
  }, [actionMessage])
  async function copyEntry(entry: MenuEntry, contents: boolean) {
    const generation = ++actionGeneration.current
    setActionMessage(null)
    try {
      if (contents && !client.connected) throw new Error('The daemon is disconnected.')
      const text = contents
        ? await readWorkspaceFileForCopy(client, root, entry.relativePath)
        : entry.absolutePath
      if (generation !== actionGeneration.current) return
      if (!(await One.Clipboard.setString(text))) throw new Error('Could not copy to clipboard.')
      if (generation === actionGeneration.current) setActionMessage('Copied')
    } catch (cause) {
      if (generation === actionGeneration.current)
        setActionMessage(cause instanceof Error ? cause.message : 'Could not copy.')
    }
  }

  function menu(
    entry: MenuEntry,
    row: ReactElement,
    disabled = false,
    onOpenChange?: (open: boolean) => void,
  ) {
    if (!local) return row
    return (
      <ContextMenu.Root
        onOpenChange={(open) => {
          if (open) setRequestedApps(true)
          onOpenChange?.(open)
        }}
      >
        <ContextMenu.Trigger>{row}</ContextMenu.Trigger>
        <ContextMenu.Popup className={styles.menu}>
          {openApps.preferred && (
            <ContextMenu.Item
              className={styles.menuItem}
              label={`Open in ${openApps.preferred.label}`}
              onClick={() => {
                const app = openApps.preferred
                if (app)
                  void openWorkspacePathInApp(entry.absolutePath, app).catch(() =>
                    setActionMessage('Could not open the file.'),
                  )
              }}
            >
              <img className={styles.appIcon} src={openApps.preferred.icon} alt="" />
              Open in {openApps.preferred.label}
            </ContextMenu.Item>
          )}
          {openApps.apps.length > 0 && (
            <>
              <ContextMenu.SubmenuRoot>
                <ContextMenu.SubmenuTrigger className={styles.menuItem}>
                  Open With
                  <svg
                    className={styles.submenuArrow}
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
                    <path d="m9 6 6 6-6 6" />
                  </svg>
                </ContextMenu.SubmenuTrigger>
                <ContextMenu.Popup className={styles.menu}>
                  {openApps.apps.map((app) => (
                    <ContextMenu.Item
                      key={app.id}
                      label={app.label}
                      className={styles.menuItem}
                      onClick={() =>
                        void openWorkspacePathInApp(entry.absolutePath, app).catch(() =>
                          setActionMessage('Could not open the file.'),
                        )
                      }
                    >
                      <img className={styles.appIcon} src={app.icon} alt="" />
                      {app.label}
                    </ContextMenu.Item>
                  ))}
                </ContextMenu.Popup>
              </ContextMenu.SubmenuRoot>
              <ContextMenu.Separator className={styles.menuSeparator} />
            </>
          )}
          {!entry.isDir && (
            <ContextMenu.Item
              className={styles.menuItem}
              disabled={disabled}
              onClick={() => {
                const generation = actionGeneration.current
                void saveWorkspacePathAs(entry.absolutePath, entry.name).catch((cause) => {
                  if (generation === actionGeneration.current)
                    setActionMessage(
                      cause instanceof Error ? cause.message : 'Could not save the file.',
                    )
                })
              }}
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
                <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" />
                <path d="m7 10 5 5 5-5" />
                <path d="M12 15V3" />
              </svg>
              Save As…
            </ContextMenu.Item>
          )}
          <ContextMenu.Item
            className={styles.menuItem}
            disabled={disabled}
            onClick={() => void copyEntry(entry, false)}
          >
            Copy path
          </ContextMenu.Item>
          {!entry.isDir && (
            <ContextMenu.Item
              className={styles.menuItem}
              disabled={disabled}
              onClick={() => void copyEntry(entry, true)}
            >
              Copy file contents
            </ContextMenu.Item>
          )}
          <ContextMenu.Item
            className={styles.menuItem}
            disabled={disabled}
            onClick={() => {
              try {
                revealWorkspacePath(entry.absolutePath)
              } catch (cause) {
                setActionMessage(cause instanceof Error ? cause.message : 'Could not reveal file.')
              }
            }}
          >
            Reveal in Finder
          </ContextMenu.Item>
        </ContextMenu.Popup>
      </ContextMenu.Root>
    )
  }

  return { menu, actionMessage, setActionMessage }
}
