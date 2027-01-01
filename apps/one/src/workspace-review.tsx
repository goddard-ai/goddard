import { DesktopLanguage, desktopText } from './desktop-language'
import type { SavedReviewSource } from './panel-tabs'
import type { WorkspaceTreeState } from './workspace-tree-state'
import { useWorkspaceTreePersistence } from './workspace-tree-persistence'
import { ReviewToolbar } from './workspace-review-toolbar'
import { ReviewLinks } from './git-review-links'
import { loadReviewPatch, type ReviewedPatch } from './git-reviewed-patch'
import type { WakuClient } from '@waku/client'
import { useContext, useCallback, useEffect, useMemo, useState } from 'react'
import type { ReviewNavigation, ReviewSelection, ReviewTreeMemory, ReviewTreeVisit } from './review-navigation'
import type { ReviewScrollAnchor } from './review-scroll'
import { ReviewFiles } from './review-files'
import {
  readLatestReviewTurn,
  sameReviewSource,
  workspaceReviewFiles,
  type LastTurnReviewSource,
  type ReviewFile,
  type ReviewTarget,
  type WorkspaceReviewSource,
} from './workspace-review-data'
import styles from './workspace-review.style'

export function WorkspaceReview({
  tree,
  navigation,
  treeVisit,
  treeScope,
  privateTask,
  local,
  client,
  cwd,
  taskId,
  standalone = false,
  target,
  request,
  revision,
  initialSource,
  onSource,
  onReviewed,
  onClose,
}: {
  tree: WorkspaceTreeState
  navigation: ReviewNavigation
  treeVisit?: ReviewTreeVisit
  treeScope: string | null
  privateTask: boolean
  local: boolean
  client: WakuClient
  cwd: string
  taskId: string
  standalone?: boolean
  target?: ReviewTarget | null
  request?: { source: LastTurnReviewSource | 'uncommitted' | 'branch'; path?: string }
  initialSource?: SavedReviewSource
  onSource?: (source: SavedReviewSource) => void
  onReviewed: (patch: ReviewedPatch) => void
  revision: number
  onClose: () => void
}) {
  useWorkspaceTreePersistence(tree, treeScope, taskId, cwd, privateTask)
  const locale = useContext(DesktopLanguage)
  const [source, setSource] = useState<WorkspaceReviewSource>(
    () => request?.source ?? target?.source ?? initialSource ?? navigation.source(),
  )
  const [routeTarget, setRouteTarget] = useState(target)
  const rememberSelection = useCallback(
    (selection: ReviewSelection) => navigation.rememberSelection(source, selection),
    [navigation, source],
  )
  const rememberTree = useCallback(
    (tree: ReviewTreeMemory) => navigation.rememberTree(source, tree),
    [navigation, source],
  )
  const rememberFilter = useCallback(
    (filter: string) => navigation.rememberFilter(filter),
    [navigation],
  )
  const rememberAnchor = useCallback(
    (anchor: ReviewScrollAnchor | null) => navigation.rememberAnchor(source, anchor),
    [navigation, source],
  )
  useEffect(() => {
    navigation.rememberSource(source)
    const saved = navigation.source()
    if (saved !== initialSource) onSource?.(saved)
  }, [navigation, source, initialSource, onSource])
  const [data, setData] = useState<{
    client: WakuClient
    cwd: string
    source: WorkspaceReviewSource
    reviewed: ReviewedPatch
    files: ReviewFile[]
    completeContext: boolean
    truncated?: boolean
    notice?: string
  } | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [loading, setLoading] = useState(true)
  const [refresh, setRefresh] = useState(0)
  const [turnRetry, setTurnRetry] = useState(0)
  // A selected checkpoint stays pinned, but only a fresh lookup can label
  // it Last turn or offer it as the latest checkpoint in the source menu.
  const turnScope = useMemo(
    () => ({ client, taskId, revision, refresh, turnRetry }),
    [client, taskId, revision, refresh, turnRetry],
  )
  const [checkpoint, setCheckpoint] = useState<{
    scope: typeof turnScope
    turn: LastTurnReviewSource | null
    error: string | null
  } | null>(null)
  const latest = checkpoint?.scope === turnScope ? checkpoint : null
  useEffect(() => {
    if (standalone) return
    let active = true
    void readLatestReviewTurn(turnScope.client, turnScope.taskId, () => active).then(
      (turn) => {
        if (active) setCheckpoint({ scope: turnScope, turn, error: null })
      },
      (cause) => {
        if (!active) return
        setCheckpoint({
          scope: turnScope,
          turn: null,
          error: cause instanceof Error ? cause.message : 'Could not load task checkpoints.',
        })
      },
    )
    return () => {
      active = false
    }
  }, [turnScope, standalone])
  const current =
    data && data.client === client && data.cwd === cwd && sameReviewSource(data.source, source)
      ? data
      : null
  useEffect(() => {
    let active = true
    setLoading(true)
    setError(null)
    void (async () => {
      try {
        const { reviewed, notice } = await loadReviewPatch(
          client,
          cwd,
          source,
          routeTarget,
          current?.reviewed,
          () => active,
        )
        if (!active) return
        const { data: response, file } = reviewed
        const sections = await workspaceReviewFiles(
          client,
          cwd,
          response.patch,
          () => active,
          file?.path,
        )
        if (!active || !sections) return
        const files =
          file && sections.length === 1 ? [{ ...sections[0]!, label: file.path }] : sections
        setData((previous) => ({
          client,
          cwd,
          source,
          files:
            previous?.client === client &&
            previous.cwd === cwd &&
            sameReviewSource(previous.source, source) &&
            previous.reviewed.file?.path === file?.path &&
            previous.reviewed.data.patch === response.patch &&
            previous.files.length === files.length &&
            previous.files.every((item, index) => item.language === files[index]?.language)
              ? previous.files
              : files,
          reviewed,
          completeContext: response.completeContext,
          notice,
        }))
      } catch (cause) {
        if (active)
          setError(cause instanceof Error ? cause.message : 'Could not load review changes.')
      } finally {
        if (active) setLoading(false)
      }
    })()
    return () => {
      active = false
    }
  }, [client, cwd, source, revision, refresh, routeTarget])
  useEffect(() => {
    if (current) onReviewed(current.reviewed)
  }, [current, onReviewed])
  return (
    <section className={styles.panel} aria-label={desktopText(locale, 'transcript.review_changes')}>
      <ReviewToolbar
        source={source}
        latest={latest?.turn ?? null}
        numstat={current?.reviewed.data.numstat ?? ''}
        truncated={!!current?.truncated}
        loading={loading}
        close={onClose}
        refresh={() => setRefresh((value) => value + 1)}
        choose={(next) => {
          if (sameReviewSource(next, source)) {
            setRefresh((value) => value + 1)
            return
          }
          navigation.clearTree()
          setRouteTarget(null)
          setError(null)
          setLoading(true)
          setData(null)
          navigation.rememberSource(next)
          setSource(next)
        }}
      />
      {latest?.error && (
        <p role="alert">
          {latest.error}{' '}
          <button type="button" onClick={() => setTurnRetry((value) => value + 1)}>
            {desktopText(locale, 'common.retry')}
          </button>
        </p>
      )}
      {error && current && (
        <p role="alert">{desktopText(locale, 'diff.refresh_failed', { error })}</p>
      )}
      {!current && (
        <div className={styles.empty} role={error ? 'alert' : 'status'}>
          <strong>{desktopText(locale, error ? 'diff.unavailable' : 'diff.loading')}</strong>
          <span>{error ?? desktopText(locale, 'diff.loading_description')}</span>
        </div>
      )}
      {current && !current.completeContext && (
        <p className={styles.notice}>{desktopText(locale, 'diff.partial_context')}</p>
      )}
      {current?.notice && (
        <p role="status">{desktopText(locale, 'diff.selected_only', { error: current.notice })}</p>
      )}
      {current && (
        <ReviewLinks key={JSON.stringify(source)} client={client} cwd={cwd} local={local}>
          <ReviewFiles
            treeState={tree}
            treeVisit={treeVisit}
            source={source}
            files={current.files}
            onTruncated={
              current.truncated
                ? undefined
                : () =>
                    setData((previous) =>
                      previous === current ? { ...current, truncated: true } : previous,
                    )
            }
            completeContext={current.completeContext}
            initialPath={
              request && sameReviewSource(source, request.source)
                ? request.path
                : source === routeTarget?.source
                  ? routeTarget.path
                  : null
            }
            initialSelection={navigation.selection(source)}
            initialAnchor={navigation.anchor(source)}
            initialTree={navigation.tree(source)}
            initialFilter={navigation.filter()}
            onSelectionChange={rememberSelection}
            onTreeChange={rememberTree}
            onFilterChange={rememberFilter}
            onAnchorChange={rememberAnchor}
          />
        </ReviewLinks>
      )}
    </section>
  )
}
