import type { CommitEntry, TranscriptNotice, WakuClient } from '@waku/client'
import { createButton } from 'onyxia/pandacss'
import { useContext } from 'react'
import { DesktopLanguage } from './desktop-language'
import { GitActionIcon } from './git-action-icon'
import { LandedPush } from './landed-push'
import { landedReceipt } from './landed-receipt'
import styles from './landed-notice.style'

const Disclosure = createButton(() => styles.disclosure)
const Toggle = createButton(() => styles.toggle)
const Hash = createButton(() => styles.hashLink)

export function LandedNotice({
  notice,
  client,
  taskId,
  cwd,
  current,
  checkout,
  expanded,
  showAll,
  onExpandedChange,
  onShowAllChange,
  onCommit,
}: {
  notice: Extract<TranscriptNotice, { type: 'landed' }>
  client: WakuClient | null
  taskId: string
  cwd: string | null
  current?: () => boolean
  checkout?: string
  expanded: boolean
  showAll: boolean
  onExpandedChange: (value: boolean) => void
  onShowAllChange: (value: boolean) => void
  onCommit: (cwd: string, commit: CommitEntry) => void
}) {
  const receipt = landedReceipt(useContext(DesktopLanguage), notice, showAll)
  return (
    <div className={styles.card}>
      <div className={styles.header}>
        <Disclosure
          type="button"
          aria-expanded={expanded}
          onClick={() => onExpandedChange(!expanded)}
        >
          <GitActionIcon name="merge" size={12} />
          <span className={styles.truncated}>{receipt.title}</span>
        </Disclosure>
        {client && cwd && current && checkout && (
          <LandedPush
            key={JSON.stringify([taskId, checkout, notice.base])}
            client={client}
            taskId={taskId}
            cwd={cwd}
            base={notice.base}
            current={current}
            checkout={checkout}
          />
        )}
        <button
          type="button"
          tabIndex={-1}
          aria-label={receipt.title}
          aria-expanded={expanded}
          className={styles.chevron}
          onClick={() => onExpandedChange(!expanded)}
        >
          <GitActionIcon size={11} name={expanded ? 'collapse' : 'expand'} />
        </button>
      </div>
      {expanded && (
        <div className={styles.body}>
          {receipt.commits.map((commit) => (
            <div className={styles.commit} key={commit.sha}>
              {client && cwd && current ? (
                <Hash
                  type="button"
                  aria-label={commit.sha}
                  onClick={() => {
                    if (current()) onCommit(cwd, commit)
                  }}
                >
                  {commit.short_sha}
                </Hash>
              ) : (
                <span className={styles.hash}>{commit.short_sha}</span>
              )}
              <span className={styles.truncated}>{commit.subject}</span>
            </div>
          ))}
          {receipt.toggle ? (
            <Toggle type="button" aria-expanded={showAll} onClick={() => onShowAllChange(!showAll)}>
              {receipt.toggle}
              <span className={styles.remainder}>{receipt.remainder}</span>
              <GitActionIcon name={showAll ? 'collapse' : 'expand'} size={11} />
            </Toggle>
          ) : (
            receipt.remainder && (
              <div className={styles.commit}>
                <span className={styles.remainder}>{receipt.remainder}</span>
              </div>
            )
          )}
        </div>
      )}
    </div>
  )
}
