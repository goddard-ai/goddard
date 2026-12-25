import { createContext, useContext } from 'react'
import type { JSX } from 'one/jsx-runtime'
import { FILES_MIN_WIDTH } from './desktop-files-layout'
import { TreeResize } from './tree-resize'
import styles from './desktop-files-panel.style'

export const DesktopFilesLayout = createContext<{
  width: number | null
  maximum: number
  setWidth: (width: number) => void
} | null>(null)

export function DesktopFilesPanel({ children, className, style, ...props }: JSX.IntrinsicElements['aside']) {
  const layout = useContext(DesktopFilesLayout)
  if (!layout) return <aside className={className} style={style} {...props}>{children}</aside>
  const width = Math.min(layout.maximum, layout.width ?? 320)
  return (
    <div className={styles.frame} style={{ width }}>
      <aside className={`${className ?? ''} ${styles.content}`} style={{ ...style, width: '100%' }} {...props}>
        {children}
      </aside>
      <TreeResize
        label="Resize Files panel"
        minimum={FILES_MIN_WIDTH}
        maximum={layout.maximum}
        displayedWidth={width}
        setWidth={layout.setWidth}
      />
    </div>
  )
}
