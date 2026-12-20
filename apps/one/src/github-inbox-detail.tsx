import type { NotificationThread } from '@waku/client'
import { NSWorkspace } from 'one/macos/AppKit'
import { Markdown } from 'one/markdown'
import { InboxIcon as Icon } from './github-inbox-icons'
import type { InboxDetail } from './github-inbox-detail-data'
import styles from './github-inbox-detail.style'

export function GithubInboxDetail({
  thread,
  result,
  error,
  back,
}: {
  thread: NotificationThread
  result: InboxDetail | null
  error: string | null
  back(): void
}) {
  const detail = result?.detail
  const summary = detail?.summary
  return (
    <section
      className={styles.page}
      aria-label="GitHub detail"
      onKeyDown={(event) => {
        if (event.key === 'Escape') {
          event.stopPropagation()
          back()
        }
      }}
    >
      <div className={styles.document}>
        <div className={styles.header}>
          <button type="button" className={styles.action} onClick={back} autoFocus>
            Back to Inbox
          </button>
          {summary && (
            <>
              <Icon name={result?.kind === 'issue' ? 'issue' : 'pull'} /> {summary.state} · #
              {summary.number}
            </>
          )}
          <span className={styles.spacer} />
          <button
            type="button"
            className={styles.action}
            onClick={() => NSWorkspace.shared.open(summary?.url ?? thread.url ?? thread.repoUrl)}
          >
            <Icon name="external" /> Open in GitHub
          </button>
        </div>
        {error ? (
          <div role="alert" className={styles.error}>
            {error}
          </div>
        ) : !detail ? (
          <div className={styles.empty}>Loading GitHub detail…</div>
        ) : (
          <>
            <div className={styles.title}>{detail.summary.title}</div>
            <div className={styles.meta}>
              {[thread.repo, detail.summary.author].filter(Boolean).join(' · ')}
            </div>
            <div className={styles.separator} />
            {detail.body?.trim() ? (
              <div className={styles.body}>
                <Markdown source={detail.body} />
              </div>
            ) : (
              <div className={styles.empty}>No description.</div>
            )}
            {result?.kind === 'pullRequest' && result.detail.checks.length > 0 && (
              <div className={styles.section}>
                <div className={styles.sectionTitle}>Checks ({result.detail.checks.length})</div>
                {result.detail.checks.map((check, index) => (
                  <div key={`${check.name}-${index}`}>
                    {check.name} · {check.status}
                  </div>
                ))}
              </div>
            )}
            {result?.kind === 'pullRequest' && result.detail.commits.length > 0 && (
              <div className={styles.section}>
                <div className={styles.sectionTitle}>Commits ({result.detail.commits.length})</div>
                {result.detail.commits.map((commit) => (
                  <div key={commit.sha}>
                    {commit.sha.slice(0, 7)} · {commit.message}
                  </div>
                ))}
              </div>
            )}
            {detail.comments.length > 0 && (
              <div className={styles.section}>
                <div className={styles.sectionTitle}>Comments ({detail.comments.length})</div>
                {detail.comments.map((comment, index) => (
                  <div key={`${comment.url ?? ''}-${index}`} className={styles.card}>
                    <div className={styles.meta}>{comment.author ?? 'Unknown'}</div>
                    <div className={styles.body}>
                      <Markdown source={comment.body} />
                    </div>
                  </div>
                ))}
              </div>
            )}
          </>
        )}
      </div>
    </section>
  )
}
