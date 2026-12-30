import { useSnapshot } from 'onyxia/valtio'
import type { BossPanels } from './boss-panel-state'
import { One, type VirtualListHandle } from 'one'
import { NSWorkspace } from 'one/macos/AppKit'
import { Input, Menu, VirtualList } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useContext, useEffect, useMemo, useRef, useState } from 'react'
import type { WakuClient } from '@waku/client'
import type { WorkspaceCatalogs } from './remote-host-settings'
import { DesktopLanguage, desktopText } from './desktop-language'
import { commandIcons } from './command-icons'
import { DesktopSidePanel } from './desktop-side-panel'
import { SurfaceStrip } from './surface-chooser'
import { GitRowMenu, type GitRowAction } from './git-row-menu'
import { ReviewFiles } from './review-files'
import { ReviewLinks } from './git-review-links'
import { workspaceReviewFiles, type ReviewFile } from './workspace-review-data'
import {
  type Submission,
  type SubmissionFeed,
  submissionAge,
  submissionOwners,
  readSubmissions,
  readSubmissionDiff,
  submissionProjects,
  filterSubmissions,
} from './boss-commits'
import panel from './pasted-text-attachment.style'
import styles from './boss-commits-panel.style'
import search from './archived-settings-page.style'
import home from './desktop-home.style'

const Row = createButton(() => styles.row)

export function BossCommitsPanel({
  controls,
  visible,
  local,
  currentLocal,
  currentCatalogs,
  catalogs,
  primaryRemote,
  review,
  sourceTask,
}: {
  controls: BossPanels['commits']
  visible: boolean
  local: WakuClient | null
  currentLocal: () => WakuClient | null
  currentCatalogs: () => WorkspaceCatalogs | null
  catalogs?: WorkspaceCatalogs
  primaryRemote: boolean
  review: (row: Submission) => void
  sourceTask: (row: Submission) => void
}) {
  const locale = useContext(DesktopLanguage)
  const [feed, setFeed] = useState<SubmissionFeed>()
  const { query, project } = useSnapshot(controls)
  const [copyError, setCopyError] = useState(false)
  const list = useRef<VirtualListHandle>(null)
  const buttons = useRef(new Map<string, HTMLButtonElement>())
  const pending = useRef<string | null>(null)
  useEffect(() => {
    if (!visible) return
    let active = true
    let timer: ReturnType<typeof setTimeout> | undefined
    async function refresh() {
      const result = await readSubmissions(
        submissionOwners(local, currentLocal, catalogs, currentCatalogs),
      )
      if (!active) return
      setFeed(result)
      timer = setTimeout(refresh, 30000)
    }
    void refresh()
    return () => {
      active = false
      clearTimeout(timer)
    }
  }, [visible, local, currentLocal, catalogs, currentCatalogs])
  const rows = useMemo(
    () => filterSubmissions(feed?.rows ?? [], query, project?.key),
    [feed, query, project],
  )
  const projects = useMemo(() => submissionProjects(feed?.rows ?? [], project), [feed, project])
  useEffect(() => {
    pending.current = null
  }, [rows])
  async function copy(text: string) {
    try {
      setCopyError(!(await One.Clipboard.setString(text)))
    } catch {
      setCopyError(true)
    }
  }
  if (!visible) return null
  const title = desktopText(locale, 'boss.commits')
  const prompt = desktopText(locale, 'boss.commits_search')
  const all = desktopText(locale, 'boss.history_all_projects')
  const now = Math.floor(Date.now() / 1000)
  function render(row: Submission, index: number) {
    const { commit } = row
    const age = submissionAge(now, commit.submittedAt)
    const open = () => {
      if (row.owner.current()) review(row)
    }
    const actions: GitRowAction[] = [
      { label: desktopText(locale, 'git_panel.open_commit_diff'), run: open },
    ]
    if (commit.taskId)
      actions.push({
        label: desktopText(locale, 'boss.commits_source_task'),
        run: () => {
          if (row.owner.current()) sourceTask(row)
        },
      })
    actions.push(
      {
        label: desktopText(locale, 'git_panel.copy_commit_hash'),
        separatorBefore: true,
        run: () => void copy(commit.sha),
      },
      {
        label: desktopText(locale, 'git_panel.copy_commit_message'),
        run: () => void copy(commit.body ? commit.subject + '\n\n' + commit.body : commit.subject),
      },
    )
    const url = commit.webUrl
    if (url && /^https?:\/\//i.test(url))
      actions.push({
        label: desktopText(locale, 'boss.commits_open_in_browser'),
        run: () => NSWorkspace.shared.open(url),
      })
    return (
      <GitRowMenu label={commit.subject} actions={actions}>
        <Row
          type="button"
          data-divider={index > 0}
          aria-label={commit.subject}
          aria-description={
            commit.projectName + ' · +' + commit.additions + ' · −' + commit.deletions + ' · ' + age
          }
          ref={(button) => {
            if (!button) {
              buttons.current.delete(row.key)
              return
            }
            buttons.current.set(row.key, button)
            if (pending.current === row.key) {
              pending.current = null
              button.focus()
            }
          }}
          onClick={open}
          onKeyDown={(event) => {
            if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return
            const next =
              event.key === 'ArrowUp'
                ? Math.max(0, index - 1)
                : event.key === 'ArrowDown'
                  ? Math.min(rows.length - 1, index + 1)
                  : event.key === 'Home'
                    ? 0
                    : event.key === 'End'
                      ? rows.length - 1
                      : null
            if (next === null) return
            event.preventDefault()
            event.stopPropagation()
            const key = rows[next]!.key
            const button = buttons.current.get(key)
            pending.current = button ? null : key
            if (!button) list.current?.scrollToIndex({ index: next, animated: false, viewPosition: 0.5 })
            button?.focus()
          }}
        >
          {commit.subject}
          <span className={styles.meta}>
            <span className={styles.project}>
              {primaryRemote || row.owner.host ? commandIcons.globe(12) : commandIcons.folder(12)}
              <span className={styles.name}>{commit.projectName}</span>
            </span>
            <span className={styles.added}>+{commit.additions}</span>
            <span className={styles.removed}>−{commit.deletions}</span>
            <span className={styles.age}>{age}</span>
          </span>
        </Row>
      </GitRowMenu>
    )
  }
  return (
    <DesktopSidePanel data-boss-commits="" surface="commits" aria-label={title} className={panel.panel}>
      <SurfaceStrip focusActive />
      <div className={styles.feed}>
        <div className={styles.filters}>
          <div className={search.search}>
            {commandIcons.search(13)}
            <Input
              aria-label={prompt}
              placeholder={prompt}
              value={query}
              onValueChange={(value) => {
                controls.query = value
              }}
              className={search.input}
            />
          </div>
          <Menu.Root>
            <Menu.Trigger className={styles.picker}>
              {projects.find((p) => p.key === project?.key)?.label ?? all}
            </Menu.Trigger>
            <Menu.Popup className={home.taskMenu}>
              <Menu.Item
                className={home.taskMenuItem}
                onClick={() => {
                  controls.project = undefined
                }}
              >
                {all}
              </Menu.Item>
              {projects.map((item) => (
                <Menu.Item
                  className={home.taskMenuItem}
                  key={item.key}
                  onClick={() => {
                    controls.project = item
                  }}
                >
                  {item.label}
                </Menu.Item>
              ))}
            </Menu.Popup>
          </Menu.Root>
        </div>
        {copyError && (
          <div role="alert" className={styles.feedback}>
            Could not copy to clipboard.
          </div>
        )}
        {feed?.unavailable && (
          <div role="status" className={styles.feedback}>
            {desktopText(locale, 'boss.commits_unavailable')}
          </div>
        )}
        {!rows.length && !feed?.unavailable && (
          <div role="status" className={styles.feedback}>
            {desktopText(
              locale,
              !feed
                ? 'boss.commits_loading'
                : project || query.trim()
                  ? 'boss.commits_no_matches'
                  : 'boss.commits_empty',
            )}
          </div>
        )}
        {!!rows.length && (
          <VirtualList
            key={JSON.stringify([query, project?.key])}
            ref={list}
            items={rows}
            itemKey={(row) => row.key}
            estimatedRowHeight={44}
            style={{ flex: 1, minHeight: 0 }}
            renderItem={render}
          />
        )}
      </div>
    </DesktopSidePanel>
  )
}

export function SubmittedDiffPanel({ row, primaryRemote }: { row: Submission; primaryRemote: boolean }) {
  const locale = useContext(DesktopLanguage)
  const [review, setReview] = useState<{ files: ReviewFile[]; complete: boolean } | null>()
  const { owner, commit } = row
  useEffect(() => {
    let active = true
    const current = () => active && owner.current()
    setReview(undefined)
    void (async () => {
      const result = await readSubmissionDiff(row)
      if (!result || !current()) throw new Error()
      const files = await workspaceReviewFiles(owner.client, commit.workspace, result.patch, current)
      if (!files || !current()) throw new Error()
      setReview({ files, complete: result.completeContext })
    })().catch(() => {
      if (active) setReview(null)
    })
    return () => {
      active = false
    }
  }, [row])
  return (
    <DesktopSidePanel data-boss-commits="" surface="review" aria-label="Review" className={panel.panel}>
      <SurfaceStrip focusActive />
      <div className={styles.feedback}>
        {commit.sha.slice(0, 8)} · {commit.subject}
      </div>
      {review && owner.current() ? (
        <ReviewLinks client={owner.client} cwd={commit.workspace} local={!primaryRemote && !owner.host}>
          {!review.complete && (
            <div className={styles.feedback}>{desktopText(locale, 'diff.partial_context')}</div>
          )}
          <ReviewFiles files={review.files} completeContext={review.complete} />
        </ReviewLinks>
      ) : (
        <div role="status" className={styles.feedback}>
          {desktopText(locale, review === undefined ? 'diff.loading' : 'boss.commits_unavailable')}
        </div>
      )}
    </DesktopSidePanel>
  )
}
