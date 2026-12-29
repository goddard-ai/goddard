import type { ReviewQueue, WakuClient } from '@waku/client'
import { useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { AlertDialog, VirtualList, Tooltip } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { appearanceIcons as icons } from './appearance-icons'
import { DesktopLanguage, desktopText } from './desktop-language'
import { GitRowMenu } from './git-row-menu'
import { selectGitRow, type GitSelection } from './git-settings'
import { sidebarAge } from './sidebar-age'
import {
  applyReview,
  readReview,
  releaseConfirmation,
  releaseRange,
  reviewRows,
  reviewStatus,
  type ReviewAction,
} from './projects-review'
import panel from './git-panel.style'
import git from './git-settings-page.style'
import common from './github-inbox-page.style'
import styles from './projects-review-page.style'

const Select = createButton(() => git.selectRow)
const Decide = createButton(() => styles.decide)
const Cut = createButton(() => styles.release)
const Refresh = createButton(() => common.action)
const Confirm = createButton(() => styles.confirm)
const marks = {
  needs_review: icons.reviewRequired,
  approved: icons.passing,
  auto: icons.passing,
  rejected: icons.alert,
  reverted: icons.minus,
}
export type ReviewKeys = (action: 'selectReview' | 'dismissProjects') => boolean

export function ProjectsReviewPage({
  client,
  cwd,
  valid,
  search,
  filter,
  keys,
  view,
  release,
  notify,
}: {
  client: WakuClient | null
  cwd: string
  valid(): boolean
  search: ReactNode
  filter: string
  keys: { current: ReviewKeys | null }
  view: { selection: GitSelection }
  release(prompt: string, current: () => boolean): Promise<void>
  notify(message: string): void
}) {
  const locale = useContext(DesktopLanguage)
  const t = (key: Parameters<typeof desktopText>[1]) => desktopText(locale, key)
  const [queue, setQueue] = useState<ReviewQueue | null>()
  const [branch, setBranch] = useState('dev')
  const [error, setError] = useState('')
  const [pending, setPending] = useState(false)
  const [confirmation, ask] = useState<{
    queue: ReviewQueue
    action: ReviewAction
    title: string
    body: string
  }>()
  const [selection, select] = useState<GitSelection>(view.selection)
  useLayoutEffect(() => {
    view.selection = selection
  }, [view, selection])
  const generation = useRef(0)
  const running = useRef(false)
  const rows = useMemo(() => (queue ? reviewRows(queue, filter) : []), [queue, filter])
  const ordered = useMemo(
    () => rows.filter((row) => row.plan === undefined).map((row) => row.key),
    [rows],
  )
  const plan = useMemo(() => queue && releaseRange(queue), [queue])
  const ready = !!client?.connected && !pending
  const reviewBranch = queue?.reviewBranch || branch

  useLayoutEffect(() => {
    keys.current = (action) => {
      if (confirmation) return true
      if (action === 'selectReview') {
        select((prev) => ({ ...prev, keys: new Set([...prev.keys, ...ordered]) }))
        return true
      }
      if (!selection.keys.size) return false
      select({ keys: new Set() })
      return true
    }
    return () => {
      keys.current = null
    }
  }, [keys, ordered, selection, confirmation])
  function install(value: ReviewQueue | null) {
    ask(undefined)
    setQueue(value)
    const present = new Set(value?.entries.map((entry) => entry.commit.sha))
    select((prev) => ({
      keys: new Set([...prev.keys].filter((key) => present.has(key))),
      anchor: prev.anchor && present.has(prev.anchor) ? prev.anchor : undefined,
    }))
  }
  async function refresh() {
    if (!client?.connected || !valid() || running.current) return
    const version = ++generation.current
    setError('')
    ask(undefined)
    try {
      const value = await readReview(client, cwd)
      if (version !== generation.current || !valid()) return
      install(value)
      if (!value?.reviewBranch) {
        const settings = await client.request({ type: 'getSettings' })
        if (version === generation.current && valid() && settings.type === 'settings')
          setBranch(settings.settings.qa_branch?.trim() || 'dev')
      }
    } catch (cause) {
      if (version === generation.current)
        setError(cause instanceof Error ? cause.message : 'Could not load review queue.')
    }
  }
  useLayoutEffect(() => {
    setQueue(undefined)
    setPending(false)
    running.current = false
    ask(undefined)
    return () => {
      generation.current++
    }
  }, [client, cwd])
  useEffect(() => {
    void refresh()
  }, [client, client?.connected, cwd])
  async function execute(expected: ReviewQueue, action: ReviewAction) {
    if (!client?.connected || !valid() || running.current || queue !== expected) return
    const version = ++generation.current
    running.current = true
    setPending(true)
    setError('')
    ask(undefined)
    try {
      const current = () => version === generation.current && valid()
      const result = await applyReview(client, cwd, expected, action, current, (prompt) =>
        release(prompt, current),
      )
      if (version !== generation.current || !valid()) return
      install(result.queue)
      if (result.changed) setError(t('projects.review_release_changed'))
    } catch (cause) {
      const message = cause instanceof Error ? cause.message : 'Review failed.'
      if (version === generation.current) setError(message)
      else notify(message)
    } finally {
      if (version === generation.current) {
        running.current = false
        setPending(false)
      }
    }
  }
  const awaiting = queue?.entries.filter((entry) => reviewStatus(entry) === 'needs_review').length ?? 0
  return (
    <>
      <div className={common.toolbar}>
        {search}
        <span className={common.spacer} />
        <Refresh disabled={!ready} aria-label={t('common.refresh')} onClick={() => void refresh()}>
          {icons.refresh(13)}
        </Refresh>
      </div>
      {error && (
        <div role="alert" className={common.error}>
          {error}
        </div>
      )}
      {queue ? (
        <>
          <div className={styles.summary}>
            {icons.reviewCommit(12)}
            <span>
              {desktopText(locale, 'projects.review_train', {
                approved: plan?.entries.length ?? 0,
                total: queue.entries.length,
              })}
            </span>
            {awaiting > 0 && (
              <span>{desktopText(locale, 'projects.review_pending_count', { count: awaiting })}</span>
            )}
            <span className={common.spacer} />
            <Cut
              disabled={!ready || !plan}
              onClick={() => {
                if (plan)
                  ask({
                    queue,
                    action: { type: 'release' },
                    title: desktopText(locale, 'projects.review_release_confirm', { branch: plan.base }),
                    body: releaseConfirmation(plan, locale),
                  })
              }}
            >
              {icons.merged(11)}
              {t('projects.review_cut_release')}
            </Cut>
          </div>
          {queue.truncated && <div className={styles.warning}>{t('projects.review_truncated')}</div>}
          {!rows.length ? (
            <div className={common.empty}>
              {queue.entries.length
                ? t('github.no_matches')
                : desktopText(locale, 'projects.review_empty', { branch: reviewBranch })}
            </div>
          ) : (
            <VirtualList
              items={rows}
              estimatedRowHeight={30}
              itemKey={(row) => row.key}
              style={{ flex: 1, minHeight: 0, paddingBottom: 78 }}
              renderItem={({ entry, plan }) => {
                if (plan !== undefined)
                  return (
                    <div className={styles.plan}>
                      {icons.passing(10)}
                      <span className={styles.label}>{plan}</span>
                    </div>
                  )
                const { commit } = entry
                const status = reviewStatus(entry)
                const selected = selection.keys.has(commit.sha)
                const approve = {
                  label: t('projects.review_approve'),
                  run: () => void execute(queue, { type: 'reviewApprove', sha: commit.sha }),
                }
                const reject = {
                  label: t('projects.review_reject'),
                  run: () =>
                    ask({
                      queue,
                      action: { type: 'reviewReject', sha: commit.sha },
                      title: desktopText(locale, 'projects.confirm_reject', {
                        commit: commit.short_sha + ' ' + commit.subject,
                      }),
                      body: desktopText(locale, 'projects.confirm_reject_detail', {
                        branch: reviewBranch,
                      }),
                    }),
                }
                const actions =
                  !ready || (selected && selection.keys.size > 1)
                    ? []
                    : [
                        ...(status === 'needs_review' || entry.rejected ? [approve] : []),
                        ...(status === 'needs_review' || entry.approved ? [reject] : []),
                      ]
                const row = (
                  <div className={styles.row} data-selected={selected}>
                    <Select
                      aria-pressed={selected}
                      aria-label={commit.short_sha + ' ' + commit.subject}
                      onClick={(event) => select(selectGitRow(selection, ordered, commit.sha, event))}
                    />
                    <span className={styles.status} data-status={status}>
                      {marks[status](12)}
                    </span>
                    <span className={styles.sha}>{commit.short_sha}</span>
                    <span className={styles.subject}>{commit.subject}</span>
                    <span>
                      {commit.author} · {sidebarAge(commit.authored_at * 1000, Date.now(), locale)}
                    </span>
                    {!!entry.reviews.length && (
                      <span>
                        {entry.reviews.map((r) => r.reviewer.split('<')[0]!.trim()).join(', ')}
                      </span>
                    )}
                    <span className={styles.status} data-status={status}>
                      {t(`projects.review_${status}`)}
                    </span>
                    {queue.frontier === commit.sha && (
                      <span className={styles.frontier}>{t('projects.review_frontier')}</span>
                    )}
                    {ready &&
                      status === 'needs_review' &&
                      [approve, reject].map((action) => (
                        <Tooltip.Root key={action.label}>
                          <Tooltip.Trigger
                            render={
                              <Decide
                                data-reject={action === reject}
                                aria-label={action.label}
                                onClick={action.run}
                              />
                            }
                          >
                            {action === reject ? icons.alert(12) : icons.passing(12)}
                          </Tooltip.Trigger>
                          <Tooltip.Popup>{action.label}</Tooltip.Popup>
                        </Tooltip.Root>
                      ))}
                  </div>
                )
                return actions.length ? (
                  <GitRowMenu
                    label={commit.short_sha}
                    actions={actions}
                    onOpenChange={(open) => {
                      if (open && !selected) select({ keys: new Set([commit.sha]), anchor: commit.sha })
                    }}
                  >
                    {row}
                  </GitRowMenu>
                ) : (
                  row
                )
              }}
            />
          )}
        </>
      ) : (
        !error && (
          <div className={common.empty}>
            {!client
              ? t('github.unavailable')
              : queue === undefined
                ? t('github.loading')
                : desktopText(locale, 'projects.review_no_queue', { branch })}
          </div>
        )
      )}
      {confirmation && ready && (
        <AlertDialog.Root
          open
          onOpenChange={(open) => {
            if (!open) ask(undefined)
          }}
        >
          <AlertDialog.Viewport>
            <AlertDialog.Backdrop />
            <AlertDialog.Popup
              className={panel.confirmCard}
              onKeyDown={(event) => {
                event.stopPropagation()
                if (event.key === 'Escape' && !event.nativeEvent.isComposing) ask(undefined)
              }}
            >
              <AlertDialog.Title className={panel.confirmTitle}>{confirmation.title}</AlertDialog.Title>
              <AlertDialog.Description className={styles.detail}>
                {confirmation.body}
              </AlertDialog.Description>
              <div className={panel.confirmActions}>
                <AlertDialog.Close autoFocus className={panel.cancel}>
                  {t('common.cancel')}
                </AlertDialog.Close>
                <Confirm
                  data-reject={confirmation.action.type === 'reviewReject'}
                  onClick={() => void execute(confirmation.queue, confirmation.action)}
                >
                  {t(
                    confirmation.action.type === 'release'
                      ? 'projects.review_cut_release'
                      : 'projects.review_reject',
                  )}
                </Confirm>
              </div>
            </AlertDialog.Popup>
          </AlertDialog.Viewport>
        </AlertDialog.Root>
      )}
    </>
  )
}
