import { FileManagerIcon, GitActionIcon } from './git-action-icon'
import { DesktopLanguage, desktopText } from './desktop-language'
import { KeyboardRowMenu } from './git-row-menu'
import { workspaceMenuActions } from './workspace-menu-actions'
import type { WakuClient, WorkingTreeEntry } from '@waku/client'
import { useContext, useEffect, useLayoutEffect, useRef, useState, type ReactElement } from 'react'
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
function WorkspaceActionIcon({ id }: { id: string }) {
  if (id === 'reveal') return <FileManagerIcon className={styles.appIcon} />
  return <GitActionIcon name={id === 'save' ? 'download' : 'copy'} size={14} />
}

export function useWorkspaceMenu(
  client: WakuClient,
  root: string,
  local: boolean,
  {
    deferApps = false,
    current,
    entries,
  }: {
    deferApps?: boolean
    current?: () => boolean
    entries?: readonly WorkingTreeEntry[] | null
  },
) {
  const locale = useContext(DesktopLanguage)
  const live = useRef<{
    client: WakuClient
    root: string
    local: boolean
    current?: () => boolean
    entries?: readonly WorkingTreeEntry[] | null
  } | null>(null)
  useLayoutEffect(() => {
    live.current = { client, root, local, current, entries }
    return () => {
      live.current = null
    }
  }, [client, root, local, current, entries])
  function available() {
    const owner = live.current
    return (
      owner?.client === client &&
      owner.root === root &&
      owner.local === local &&
      // A tree refresh can replace the file without changing its path.
      entries !== null &&
      owner.entries === entries &&
      (!current || (client.connected && !!owner.current?.()))
    )
  }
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
      if (generation !== actionGeneration.current || !available()) return
      if (!(await One.Clipboard.setString(text))) throw new Error('Could not copy to clipboard.')
      if (generation === actionGeneration.current)
        setActionMessage(desktopText(locale, 'common.copied'))
    } catch (cause) {
      if (generation === actionGeneration.current)
        setActionMessage(
          contents
            ? desktopText(locale, 'files.copy_contents_failed')
            : cause instanceof Error
              ? cause.message
              : 'Could not copy.',
        )
    }
  }

  function actionsFor(entry: MenuEntry) {
    return workspaceMenuActions(locale, entry.isDir, openApps, available, {
      open(app) {
        void openWorkspacePathInApp(entry.absolutePath, app).catch(() =>
          setActionMessage('Could not open the file.'),
        )
      },
      save() {
        const generation = actionGeneration.current
        void saveWorkspacePathAs(entry.absolutePath, entry.name, available).catch((cause) => {
          if (generation === actionGeneration.current)
            setActionMessage(
              desktopText(locale, 'files.save_as_failed', {
                error: cause instanceof Error ? cause.message : String(cause),
              }),
            )
        })
      },
      copy(contents) {
        void copyEntry(entry, contents)
      },
      reveal() {
        try {
          revealWorkspacePath(entry.absolutePath)
        } catch (cause) {
          setActionMessage(cause instanceof Error ? cause.message : 'Could not reveal file.')
        }
      },
    })
  }

  function keyboardActions(entry: MenuEntry, actions = actionsFor(entry)) {
    const keyboardApps = actions.keyboardApps()
    const { files } = actions
    return [
      ...keyboardApps.map(({ app, label, run }) => ({
        label,
        run,
        icon: <img className={styles.appIcon} src={app.icon} alt="" />,
      })),
      ...files.map((action, index) => ({
        ...action,
        icon: <WorkspaceActionIcon id={action.id} />,
        separatorBefore: index === 0 && keyboardApps.length > 0,
      })),
    ]
  }

  function menu(
    entry: MenuEntry,
    row: ReactElement,
    {
      disabled,
      onOpenChange,
      treeRow,
    }: {
      disabled: boolean
      onOpenChange?: (open: boolean) => void
      treeRow?: boolean
    },
  ) {
    if (!local) return row
    const actions = actionsFor(entry)
    function change(open: boolean) {
      if (open) setRequestedApps(true)
      onOpenChange?.(open)
    }
    const { preferred, apps, files } = actions
    const pointer = (
      <ContextMenu.Root onOpenChange={change}>
        <ContextMenu.Trigger>{row}</ContextMenu.Trigger>
        <ContextMenu.Popup className={styles.menu}>
          {preferred && (
            <ContextMenu.Item
              className={styles.menuItem}
              disabled={disabled}
              label={preferred.label}
              onClick={preferred.run}
            >
              <img className={styles.appIcon} src={preferred.app.icon} alt="" />
              {preferred.label}
            </ContextMenu.Item>
          )}
          {apps.length > 0 && (
            <>
              <ContextMenu.SubmenuRoot>
                <ContextMenu.SubmenuTrigger className={styles.menuItem}>
                  {desktopText(locale, 'files.open_with')}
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
                  {apps.map(({ app, run }) => (
                    <ContextMenu.Item
                      key={app.id}
                      label={app.label}
                      disabled={disabled}
                      className={styles.menuItem}
                      onClick={run}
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
          {files.map((action) => (
            <ContextMenu.Item
              key={action.id}
              className={styles.menuItem}
              disabled={disabled}
              onClick={action.run}
            >
              <WorkspaceActionIcon id={action.id} />
              {action.label}
            </ContextMenu.Item>
          ))}
        </ContextMenu.Popup>
      </ContextMenu.Root>
    )
    // A virtual tree owns focus itself, so it has one keyboard menu for its cursor.
    if (treeRow || disabled) return pointer
    return (
      <KeyboardRowMenu
        label={entry.relativePath}
        onOpenChange={change}
        actions={keyboardActions(entry, actions)}
      >
        {pointer}
      </KeyboardRowMenu>
    )
  }

  return { menu, keyboardActions, actionMessage, setActionMessage, available }
}
