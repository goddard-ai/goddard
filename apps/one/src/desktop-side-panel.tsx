import { createContext, useContext } from 'react'
import type { JSX } from 'one/jsx-runtime'
import { FILES_MIN_WIDTH } from './desktop-files-layout'
import { TreeResize } from './tree-resize'
import styles from './desktop-side-panel.style'

export const DesktopSidePanelLayout = createContext<{
  width: number | null
  gitWidth: number | null
  setGitWidth: (width: number) => void
  maximum: number
  setWidth: (width: number) => void
} | null>(null)

export function DesktopSidePanel({
  children, className, style, surface = 'files', ...props
}: JSX.IntrinsicElements['aside'] & { surface?: 'files' | 'git' }) {
  const layout = useContext(DesktopSidePanelLayout)
  if (!layout) return <aside className={className} style={style} {...props}>{children}</aside>
  const width = Math.min(layout.maximum, (surface === 'git' ? layout.gitWidth : layout.width) ?? 320)
  return (
    <div className={styles.frame} style={{ width }}>
      <aside className={`${className ?? ''} ${styles.content}`} style={{ ...style, width: '100%' }} {...props}>
        {children}
      </aside>
      <TreeResize
        label={surface === 'git' ? 'Resize Git panel' : 'Resize Files panel'}
        minimum={FILES_MIN_WIDTH}
        maximum={layout.maximum}
        displayedWidth={width}
        setWidth={surface === 'git' ? layout.setGitWidth : layout.setWidth}
      />
    </div>
  )
}
