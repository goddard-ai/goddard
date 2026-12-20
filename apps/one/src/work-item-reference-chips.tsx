import type { WakuClient } from '@waku/client'
import { NSWorkspace } from 'one/macos/AppKit'
import { Tooltip } from 'one/ui'
import { knownComposerWorkItems } from './composer-work-items'
import { WorkItemIcon } from './work-item-icon'
import styles from './work-item-reference-chips.style'

export function WorkItemReferenceChips({
  client,
  cwd,
  content,
}: {
  client: WakuClient | null
  cwd?: string | null
  content: string
}) {
  const items = knownComposerWorkItems(client, cwd, content)
  if (!items.length) return null
  return (
    <div className={styles.row}>
      {items.map((item) => (
        <Tooltip.Root key={item.number}>
          <Tooltip.Trigger
            className={styles.chip}
            aria-label={`Open GitHub ${item.kind === 'issue' ? 'issue' : 'pull request'} #${item.number}: ${item.title}`}
            onClick={() => NSWorkspace.shared.open(item.url)}
          >
            <svg
              className={styles.github}
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <path d="M15 22v-4a4.8 4.8 0 0 0-1-3.5c3.3-.4 6.8-1.6 6.8-7A5.4 5.4 0 0 0 19.3 4 5 5 0 0 0 19.2.5S18 0 15 2a13.4 13.4 0 0 0-7 0C5 0 3.8.5 3.8.5A5 5 0 0 0 3.7 4a5.4 5.4 0 0 0-1.5 3.5c0 5.4 3.5 6.6 6.8 7A4.8 4.8 0 0 0 8 18v4" />
              <path d="M8 19c-3 .9-3-1.5-4-2" />
            </svg>
            <WorkItemIcon item={item} size={10} />
            <span className={styles.number}>#{item.number}</span>
            <span className={styles.title}>{item.title}</span>
          </Tooltip.Trigger>
          <Tooltip.Popup
            className={styles.tooltip}
            side="bottom"
            sideOffset={6}
          >{`#${item.number} — ${item.title}`}</Tooltip.Popup>
        </Tooltip.Root>
      ))}
    </div>
  )
}
