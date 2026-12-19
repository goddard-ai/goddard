import type { CommitEntry } from '@waku/client'
import { createButton } from 'onyxia/pandacss'
import styles from './git-history-row.style'

export type CommitLane = 'head' | 'worktree' | 'baseHead' | 'firstBase' | 'base'

const Row = createButton(() => styles.row)

function age(authoredAt: number): string {
  const seconds = Math.max(0, Math.floor(Date.now() / 1000 - authoredAt))
  if (seconds < 60) return 'just now'
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m`
  if (seconds < 86400) return `${Math.floor(seconds / 3600)}h`
  return `${Math.floor(seconds / 86400)}d`
}

function Graph({ lane }: { lane: CommitLane }) {
  const base = lane === 'baseHead' || lane === 'firstBase' || lane === 'base'
  const x = base ? 13.5 : 5.5
  return (
    <svg className={styles.graph} width="18" height="26" viewBox="0 0 18 26" aria-hidden="true">
      {lane === 'firstBase' ? (
        <path className={styles.line} d="M5.5 0 C5.5 6.5 13.5 6.5 13.5 13 M13.5 13 V26" />
      ) : (
        <path
          className={styles.line}
          d={`M${x} ${lane === 'head' || lane === 'baseHead' ? 13 : 0} V26`}
        />
      )}
      <circle className={base ? styles.baseDot : styles.worktreeDot} cx={x} cy="13" r="3" />
    </svg>
  )
}

export function GitHistoryRow({
  commit,
  lane,
  unpushed,
  selected,
  onOpen,
}: {
  commit: CommitEntry
  lane?: CommitLane
  unpushed?: boolean
  selected?: boolean
  onOpen: () => void
}) {
  return (
    <Row type="button" aria-current={selected ? 'true' : undefined} onClick={onOpen}>
      {lane && <Graph lane={lane} />}
      <span className={styles.subject}>{commit.subject}</span>
      {unpushed && (
        <svg
          className={styles.unpushed}
          width="10"
          height="10"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-label="Unpushed commit"
        >
          <path d="M12 19V5M5 12l7-7 7 7" />
        </svg>
      )}
      <span className={styles.age}>{age(commit.authored_at)}</span>
    </Row>
  )
}
