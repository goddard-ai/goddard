import type { TerminalTab } from './panel-tabs'
import { createContext, useContext, useState } from 'react'
import type { JSX } from 'one/jsx-runtime'
import { FILES_MIN_WIDTH, reviewPanelWidth, type fileEditorLayout } from './desktop-files-layout'
import { TreeResize } from './tree-resize'
import styles from './desktop-side-panel.style'

export const DesktopSidePanelLayout = createContext<{
  openEditor?: ReturnType<typeof fileEditorLayout>['open']
  browserVisible?: boolean
  expandedWidth: number
  remoteTerminalSide: boolean
  hideSideTerminal: () => void
  activeRemoteTerminal: string | null
  remoteCommandId?: string
  remoteCommandFinished: (id: string, command: import('@waku/client').CustomCommand,
    code: number | null, preview: import('./terminal-layout').DesktopTerminal['commandPreview']) => void
  syncRemoteTabs: (rows: TerminalTab[], selected: string | null, reveal: boolean, restoring: boolean) => void
  showSideTerminal: boolean
  terminalWidth: number
  setRemoteDockSurface: (surface: 'side' | 'floating' | null) => void
  width: number | null
  gitTopHeight: number
  setGitTopHeight: (height: number) => void
  gitWidth: number | null
  setGitWidth: (width: number) => void
  maximum: number
  setWidth: (width: number) => void
} | null>(null)

export function DesktopSidePanel({
  children, className, style, surface = 'files', ...props
}: JSX.IntrinsicElements['aside'] & { surface?: 'employee' | 'resources' | 'goals' | 'commits' | 'files' | 'git' | 'review' | 'browser' | 'background' | 'pullRequest' | 'paste' | 'plan' }) {
  const layout = useContext(DesktopSidePanelLayout)
  const [resizedReview, setResizedReview] = useState(false)
  if (!layout) return <aside className={className} style={style} {...props}>{children}</aside>
  const width = layout.expandedWidth || (surface === 'review'
    ? reviewPanelWidth(layout.width, resizedReview, layout.maximum)
    : Math.min(layout.maximum, (surface === 'git' ? layout.gitWidth : layout.width) ?? 320))
  const label = surface === 'employee' ? 'Resize employee chat panel' : surface === 'resources' ? 'Resize resources panel' : surface === 'goals' ? 'Resize tasks panel' : surface === 'commits' ? 'Resize commits panel' : surface === 'background' ? 'Resize background work panel' : surface === 'pullRequest' ? 'Resize pull request panel' : surface === 'plan' ? 'Resize plan panel' : surface === 'paste' ? 'Resize pasted text panel' : surface === 'browser' ? 'Resize browser panel' : surface === 'review' ? 'Resize review panel'
    : surface === 'git' ? 'Resize Git panel' : 'Resize Files panel'
  return (
    <div
      className={styles.frame}
      data-panel-width
      data-maximized-panel={layout.expandedWidth ? true : undefined}
      style={{ width, display: props.hidden || (layout.browserVisible && surface !== 'browser') ? 'none' : undefined }}
    >
      <aside className={`${className ?? ''} ${styles.content}`} style={{ ...style, width: '100%', maxWidth: 'none' }} {...props}>
        {children}
      </aside>
      {!layout.expandedWidth && <TreeResize
        label={label}
        minimum={FILES_MIN_WIDTH}
        maximum={layout.maximum}
        displayedWidth={width}
        setWidth={(width) => {
          if (surface === 'git') layout.setGitWidth(width)
          else {
            if (surface === 'review') setResizedReview(true)
            layout.setWidth(width)
          }
        }}
      />}
    </div>
  )
}

export function TerminalPanelResize() {
  const layout = useContext(DesktopSidePanelLayout)
  return layout && !layout.expandedWidth && (
    <TreeResize
      label="Resize terminal panel"
      minimum={FILES_MIN_WIDTH}
      maximum={layout.maximum}
      displayedWidth={layout.terminalWidth}
      setWidth={layout.setWidth}
    />
  )
}
