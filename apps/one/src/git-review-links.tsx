import { DesktopLanguage, desktopText } from './desktop-language'
import type { WakuClient } from '@waku/client'
import { Tooltip } from 'one/ui'
import toolbar from './workspace-review-toolbar.style'
import { FileManager } from 'one/macos/Foundation'
import { createButton } from 'onyxia/pandacss'
import { createContext, useContext, useEffect, useState, type ReactNode } from 'react'
import { useWorkspaceMenu } from './workspace-menu'
import { openEditorFile } from './workspace-open-in.macos'
import { gitCheckoutRoot, reviewMenuEntry } from './git-reveal'
import type { DiffFile } from './git-diff-stack'
import styles from './git-review-links.style'

const Link = createButton(() => styles.link)
const Context = createContext<{
  local: boolean
  root: string | null
  actions: ReturnType<typeof useWorkspaceMenu>
} | null>(null)

export function ReviewLinks({
  client,
  cwd,
  local,
  current,
  children,
}: {
  client: WakuClient
  cwd: string
  local: boolean
  current?: () => boolean
  children: ReactNode
}) {
  const [checkout, setCheckout] = useState<{
    client: WakuClient
    cwd: string
    root: string
  } | null>(null)
  const root = local && checkout?.client === client && checkout.cwd === cwd ? checkout.root : null
  useEffect(() => {
    if (!local) return
    let active = true
    void gitCheckoutRoot(client, cwd).then(
      (root) => {
        if (active) setCheckout({ client, cwd, root })
      },
      () => {
        if (active) setCheckout(null)
      },
    )
    return () => {
      active = false
    }
  }, [client, cwd, local])
  return (
    <CheckoutLinks client={client} root={root} local={local} current={current}>
      {children}
    </CheckoutLinks>
  )
}

export function CheckoutLinks({
  client,
  root,
  local,
  deferApps,
  current,
  children,
}: {
  client: WakuClient
  root: string | null
  local: boolean
  deferApps?: boolean
  current?: () => boolean
  children: ReactNode
}) {
  const actions = useWorkspaceMenu(client, root ?? '', local, { deferApps, current })
  return (
    <Context.Provider value={{ local, root, actions }}>
      {actions.actionMessage && <p role="status">{actions.actionMessage}</p>}
      {children}
    </Context.Provider>
  )
}

export function ReviewPath({
  path,
  name = path,
  className,
}: {
  path: string
  name?: string
  className?: string
}) {
  return (
    <Tooltip.Root>
      <Tooltip.Trigger render={<span />} className={className}>
        {name}
      </Tooltip.Trigger>
      <Tooltip.Popup className={toolbar.tip} side="bottom">
        {path}
      </Tooltip.Popup>
    </Tooltip.Root>
  )
}

export function ReviewFileLink({
  file,
  status,
  showPath = false,
  disabled = false,
  onMenuChange,
}: {
  file: Pick<DiffFile, 'path' | 'label'>
  status?: string
  showPath?: boolean
  disabled?: boolean
  onMenuChange?: (open: boolean) => void
}) {
  const locale = useContext(DesktopLanguage)
  const context = useContext(Context)
  const entry = reviewMenuEntry(context?.local ? context.root : null, file.path)
  const path = entry?.absolutePath
  const [existing, setExisting] = useState<{ path: string; isDir: boolean } | null>(null)
  useEffect(() => {
    if (!path || status !== undefined) return
    const info = FileManager.default.fileExistsAtPathIsDirectory(path)
    setExisting(info.$ret ? { path, isDir: info.$out.isDirectory } : null)
  }, [path, status])
  const label =
    showPath && file.path ? <ReviewPath path={file.path} name={file.label} /> : file.label
  if (!context || !file.path) return <span className={styles.path}>{label}</span>
  // Archive previews already include Git status. Avoid a filesystem probe for every row.
  const available = status === undefined ? existing?.path === path : !status.includes('D')
  const { actions, local } = context
  const link = (
    <Link
      type="button"
      disabled={disabled}
      onClick={() => {
        if (!actions.available()) return
        if (!local) return actions.setActionMessage(desktopText(locale, 'errors.remote_host_path'))
        if (!path) return actions.setActionMessage('The file path is unavailable.')
        void openEditorFile(path, undefined).catch(() =>
          actions.setActionMessage('Could not open the file.'),
        )
      }}
    >
      {label}
    </Link>
  )
  return (
    <div className={styles.path}>
      {entry && available
        ? actions.menu({ ...entry, isDir: status === undefined && !!existing?.isDir }, link, {
            disabled,
            onOpenChange: onMenuChange,
          })
        : link}
    </div>
  )
}
