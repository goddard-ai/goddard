import type { NotificationThread, WakuClient } from '@waku/client'
import { NSWorkspace } from 'one/macos/AppKit'
import { GuidedMarkdown } from './guided-markdown'
import { TextArea } from 'one/ui'
import { useMemo, useRef, useState, useSyncExternalStore } from 'react'
import { InboxIcon as Icon } from './github-inbox-icons'
import type { InboxDetail } from './github-inbox-detail-data'
import styles from './github-inbox-detail.style'
import { githubCommentStore } from './github-comment-store'

const empty = { draft: '', posting: false, error: null } as const
const emptySnapshot = () => empty
const emptySubscribe = () => () => {}

export function GithubInboxDetail({
  backLabel,
  panelComment,
  thread,
  result,
  error,
  back,
  client,
  owner,
  current,
  refresh,
  refreshError,
  startTask,
  fixTask,
}: {
  backLabel?: string
  panelComment?: ReturnType<typeof githubCommentStore>
  thread: Pick<NotificationThread, 'repo' | 'url' | 'repoUrl'>
  result: InboxDetail | null
  error: string | null
  back?(): void
  client: WakuClient | null
  owner: string | null
  current(): boolean
  refresh(item: InboxDetail): void
  refreshError: string | null
  startTask(item: InboxDetail, fixChecks: boolean): void
  fixTask(item: InboxDetail): Promise<void>
}) {
  const [actionError, setActionError] = useState<string | null>(null)
  const [fixing, setFixing] = useState(false)
  const fixingRef = useRef(false)
  const inboxComment = useMemo(
    () => (owner && result ? githubCommentStore(owner, result) : null),
    [owner, result?.projectId, result?.cwd, result?.kind, result?.detail.summary.number],
  )
  const comment = panelComment ?? inboxComment
  const commentState = useSyncExternalStore(
    comment?.subscribe ?? emptySubscribe,
    comment?.getSnapshot ?? emptySnapshot,
  )
  function sendComment() {
    if (!comment || !client || !result) return
    void comment.post(client, result, thread.repo, current).then((posted) => {
      if (posted && current()) refresh(result)
    })
  }
  const detail = result?.detail
  const summary = detail?.summary
  return (
    <section
      className={styles.page}
      aria-label="GitHub detail"
      onKeyDown={(event) => {
        if (back && event.key === 'Escape') {
          event.stopPropagation()
          back()
        }
      }}
    >
      <div className={styles.document}>
        <div className={styles.header}>
          {back && (
            <button type="button" className={styles.action} onClick={back} autoFocus>
              {backLabel ?? 'Back to Inbox'}
            </button>
          )}
          {summary && (
            <>
              <Icon name={result?.kind === 'issue' ? 'issue' : 'pull'} /> {summary.state} · #
              {summary.number}
            </>
          )}
          <span className={styles.spacer} />
          {result && (
            <button
              type="button"
              className={styles.action}
              onClick={() => {
                try {
                  if (!current()) throw new Error('The daemon connection changed.')
                  startTask(result, false)
                } catch (cause) {
                  setActionError(cause instanceof Error ? cause.message : 'Could not start a task.')
                }
              }}
            >
              <Icon name="plus" /> Start task
            </button>
          )}
          {result?.kind === 'pullRequest' && result.detail.summary.state === 'open' && (
            <button
              type="button"
              className={styles.action}
              disabled={fixing}
              onClick={() => {
                if (fixingRef.current) return
                fixingRef.current = true
                setFixing(true)
                setActionError(null)
                void fixTask(result)
                  .catch((cause) => {
                    if (current())
                      setActionError(
                        cause instanceof Error ? cause.message : 'Could not prepare the task.',
                      )
                  })
                  .finally(() => {
                    fixingRef.current = false
                    setFixing(false)
                  })
              }}
            >
              <Icon name="wrench" /> {fixing ? 'Preparing…' : 'Fix'}
            </button>
          )}
          {result?.kind === 'pullRequest' && result.detail.summary.checkStatus === 'failing' && (
            <button
              type="button"
              className={styles.action}
              onClick={() => {
                try {
                  if (!current()) throw new Error('The daemon connection changed.')
                  startTask(result, true)
                } catch (cause) {
                  setActionError(cause instanceof Error ? cause.message : 'Could not start a task.')
                }
              }}
            >
              <Icon name="hammer" /> Fix checks
            </button>
          )}
          <button
            type="button"
            className={styles.action}
            onClick={() => NSWorkspace.shared.open(summary?.url ?? thread.url ?? thread.repoUrl)}
          >
            <Icon name="external" /> Open in GitHub
          </button>
        </div>
        {actionError && (
          <div className={styles.error} role="alert">
            {actionError}
          </div>
        )}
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
                <GuidedMarkdown source={detail.body} />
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
                      <GuidedMarkdown source={comment.body} />
                    </div>
                  </div>
                ))}
              </div>
            )}
            <div className={styles.composer}>
              <TextArea
                className={styles.input}
                aria-label="Comment"
                placeholder="Write a comment…"
                value={commentState.draft}
                onValueChange={(value) => comment?.edit(value)}
                readOnly={!comment}
                onKeyDown={(event) => {
                  if (!panelComment || event.nativeEvent.isComposing) return
                  if (event.key === 'Escape') panelComment.edit('')
                  else if (event.key === 'Enter' && !event.shiftKey) sendComment()
                  else return
                  event.preventDefault()
                  event.stopPropagation()
                }}
              />
              <button
                type="button"
                className={styles.send}
                aria-label="Post comment"
                disabled={!comment || !client || commentState.posting || !commentState.draft.trim()}
                onClick={sendComment}
              >
                <Icon name="send" />
              </button>
            </div>
            {commentState.error && (
              <div className={styles.error} role="alert">
                {commentState.error}
              </div>
            )}
            {refreshError && (
              <div className={styles.error} role="alert">
                {refreshError}
              </div>
            )}
          </>
        )}
      </div>
    </section>
  )
}
