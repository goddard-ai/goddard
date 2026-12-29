import type { NotificationThread, WakuClient } from '@waku/client'
import { NSWorkspace } from 'one/macos/AppKit'
import { GithubMarkdown } from './github-markdown'
import { TextArea, Tooltip } from 'one/ui'
import { useContext, useMemo, useRef, useState, useSyncExternalStore } from 'react'
import { InboxIcon as Icon } from './github-inbox-icons'
import type { InboxDetail } from './github-inbox-detail-data'
import styles from './github-inbox-detail.style'
import { createButton } from 'onyxia/pandacss'
import {
  detailAge,
  detailMeta,
  githubCommentKey,
  githubCommitRows,
  githubItemState,
} from './github-detail-rows'
import { checkDestination, checkDuration } from './github-checks'
import { appearanceIcons } from './appearance-icons'
import { DesktopLanguage, desktopText } from './desktop-language'
import colors from './task-row.style'
import { githubCommentStore } from './github-comment-store'

const Action = createButton(() => styles.action)
const Check = createButton(() => styles.check)
const statusIcons = {
  passing: [appearanceIcons.passing, colors.checkPassing],
  pending: [appearanceIcons.hourglass, colors.checkPending],
  failing: [appearanceIcons.failing, colors.checkFailing],
} as const

const empty = { draft: '', posting: false, error: null } as const
const emptySnapshot = () => empty
const emptySubscribe = () => () => {}

function SectionTitle({ label, count }: { label: string; count: number }) {
  return (
    <div className={styles.sectionTitle}>
      {label}
      <span className={styles.count}>{count}</span>
    </div>
  )
}

export function GithubInboxDetail({
  openRun,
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
  openRun?(item: InboxDetail, run: number): void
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
  const locale = useContext(DesktopLanguage)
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
  const state = summary && githubItemState(summary, locale)
  const now = Math.floor(Date.now() / 1000) * 1000
  const commits = useMemo(
    () =>
      result?.kind === 'pullRequest'
        ? githubCommitRows(
            result.detail,
            thread.repoUrl,
            thread.repo,
            result.detail.summary.number,
            now,
            locale,
          )
        : null,
    [result, thread.repoUrl, thread.repo, now, locale],
  )
  return (
    <section
      className={styles.page}
      aria-label="GitHub detail"
      onKeyDown={(event) => {
        if (back && event.key === 'Escape' && !event.nativeEvent.isComposing && !event.repeat) {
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
          {summary && state && (
            <span className={[styles.state, colors[state.color]].join(' ')}>
              {appearanceIcons[state.icon](13)} {state.label} · #{summary.number}
            </span>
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
              <Icon name="plus" /> {desktopText(locale, 'github.start_task')}
            </button>
          )}
          {result?.kind === 'pullRequest' && result.detail.summary.state === 'open' && (
            <Tooltip.Root>
              <Tooltip.Trigger
                render={
                  <Action
                    type="button"
                    disabled={fixing}
                    aria-label={desktopText(locale, 'github.fix_tooltip')}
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
                  />
                }
              >
                <Icon name="wrench" />{' '}
                {desktopText(locale, fixing ? 'github.fix_preparing' : 'github.fix')}
              </Tooltip.Trigger>
              <Tooltip.Popup>{desktopText(locale, 'github.fix_tooltip')}</Tooltip.Popup>
            </Tooltip.Root>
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
              <Icon name="hammer" /> {desktopText(locale, 'github.fix_checks')}
            </button>
          )}
          <button
            type="button"
            className={styles.action}
            onClick={() => NSWorkspace.shared.open(summary?.url ?? thread.url ?? thread.repoUrl)}
          >
            <Icon name="external" /> {desktopText(locale, 'github.open_external')}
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
          <div className={styles.empty}>{desktopText(locale, 'github.loading')}</div>
        ) : (
          <>
            <div className={styles.title}>{detail.summary.title}</div>
            <div className={styles.meta}>{detailMeta(detail.summary, now, locale)}</div>
            <div className={styles.separator} />
            {detail.body?.trim() ? (
              <div className={styles.body}>
                <GithubMarkdown source={detail.body} />
              </div>
            ) : (
              <div className={styles.empty}>{desktopText(locale, 'github.no_description')}</div>
            )}
            {result?.kind === 'pullRequest' && (
              <div className={styles.checks}>
                <SectionTitle
                  label={desktopText(locale, 'github.checks')}
                  count={result.detail.checks.length}
                />
                {!result.detail.checks.length && (
                  <div className={styles.noRows}>{desktopText(locale, 'github.no_checks')}</div>
                )}
                {result.detail.checks.map((check, index) => {
                  const destination = checkDestination(check, !!openRun)
                  const [icon, color] = statusIcons[check.status]
                  const status = desktopText(locale, `sidebar.pull_request_checks_${check.status}`)
                  const label = (
                    <>
                      <span role="img" aria-label={status} className={color}>
                        {icon(13)}
                      </span>
                      <span className={styles.checkName}>{check.name}</span>
                      <span>
                        {check.durationSeconds == null ? status : checkDuration(check.durationSeconds)}
                      </span>
                    </>
                  )
                  return destination ? (
                    <Check
                      key={index}
                      data-link="true"
                      onClick={() => {
                        if (!current()) return
                        if (destination.run != null) openRun?.(result, destination.run)
                        else NSWorkspace.shared.open(destination.url)
                      }}
                    >
                      {label}
                    </Check>
                  ) : (
                    <div key={index} className={styles.check}>
                      {label}
                    </div>
                  )
                })}
              </div>
            )}
            {commits && (
              <div className={styles.checks}>
                <SectionTitle
                  label={desktopText(locale, 'github.commits')}
                  count={commits.rows.length + commits.more}
                />
                {!commits.rows.length && (
                  <div className={styles.noRows}>{desktopText(locale, 'github.no_commits')}</div>
                )}
                {commits.rows.map(({ short, headline, meta, url }, index) => {
                  const label = (
                    <>
                      <span className={styles.sha}>{short}</span>
                      <span className={styles.checkName}>{headline}</span>
                      {meta && <span className={styles.commitMeta}>{meta}</span>}
                    </>
                  )
                  return url ? (
                    <Check
                      key={index}
                      data-link="true"
                      onClick={() => {
                        if (current()) NSWorkspace.shared.open(url)
                      }}
                    >
                      {label}
                    </Check>
                  ) : (
                    <div key={index} className={styles.check}>
                      {label}
                    </div>
                  )
                })}
                {commits.more > 0 && (
                  <div className={styles.more}>
                    {desktopText(locale, 'github.more_commits', { count: commits.more })}
                  </div>
                )}
              </div>
            )}
            {detail.comments.length > 0 && (
              <SectionTitle
                label={desktopText(locale, 'github.comments')}
                count={detail.comments.length}
              />
            )}
            {detail.comments.map((comment, index) => (
              <div key={`${comment.url ?? ''}-${index}`} className={styles.card}>
                <div className={styles.commentHeader}>
                  <span className={styles.author}>
                    {comment.author ?? desktopText(locale, 'github.unknown_author')}
                  </span>
                  {detailAge(comment.createdAt, now, locale)}
                </div>
                <div className={styles.commentBody}>
                  <GithubMarkdown source={comment.body} />
                </div>
              </div>
            ))}
            <div className={styles.composer}>
              <TextArea
                className={styles.input}
                aria-label={desktopText(locale, 'github.comment_placeholder')}
                placeholder={desktopText(locale, 'github.comment_placeholder')}
                value={commentState.draft}
                onValueChange={(value) => comment?.edit(value)}
                readOnly={!comment}
                onKeyDown={(event) => {
                  const action = githubCommentKey(event.nativeEvent, commentState.draft)
                  if (!action) return
                  if (action === 'clear') comment?.edit('')
                  if (action === 'submit') sendComment()
                  event.preventDefault()
                  event.stopPropagation()
                }}
              />
              <button
                type="button"
                className={styles.send}
                aria-label={desktopText(locale, 'github.post_comment')}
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
