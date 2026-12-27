import type { ReactNode } from 'react'
import { Tooltip } from 'one/ui'
import { NSWorkspace } from 'one/macos/AppKit'
import styles from './git-commit-overview.style'

export function GitHubLink({
  url,
  label,
  children,
  className,
}: {
  url: string
  label: string
  children: ReactNode
  className: string
}) {
  return (
    <Tooltip.Root>
      <Tooltip.Trigger
        className={className}
        aria-label={label}
        onClick={() => NSWorkspace.shared.open(url)}
      >
        {children}
      </Tooltip.Trigger>
      <Tooltip.Popup className={styles.tooltip} side="bottom" sideOffset={6}>
        {label}
      </Tooltip.Popup>
    </Tooltip.Root>
  )
}
