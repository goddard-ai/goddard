import { abbreviateHomePath } from './home-path'
import { useContext, useEffect, useRef, useState } from 'react'
import { Input } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { DesktopLanguage, desktopText } from './desktop-language'
import { BranchCounts } from './branch-counts'
import { GitActionIcon } from './git-action-icon'
import { paletteKey } from './palette-navigation'
import {
  includeStoppedTargets,
  reviewBaseSync,
  type BaseSyncReview,
  loadSyncTargets,
  probeProject,
  pickerConflict,
  type PickerConflict,
  syncCheckout,
  syncChoiceIndex,
  syncProjectOrder,
  type SyncProject,
  type SyncScope,
  type SyncTarget,
} from './palette-sync'
import styles from './palette-sync-picker.style'

export type SyncPickerContext = {
  home: string | null
  selectedProject?: string
  scope?: SyncScope
  projects: SyncProject[]
  merge: boolean
  notify: (text: string) => void
  recover: (conflict: PickerConflict, source: 'new' | 'saved') => void
  refresh: () => void
}
const syncReviewLabels = {
  en: { review: 'Review sync', confirm: 'I checked the sync', dismissed: 'Sync notice dismissed.' },
  ja: {
    review: '同期を確認',
    confirm: '同期を確認しました',
    dismissed: '同期の通知を閉じました。',
  },
  'zh-CN': { review: '检查同步', confirm: '我已检查同步', dismissed: '已关闭同步提醒。' },
}

const Row = createButton(() => styles.row)
type Choice = {
  id: string
  label: string
  detail: string
  project?: SyncProject
  target?: SyncTarget
}
export function SyncPicker({
  context,
  close,
  back,
}: {
  context: SyncPickerContext
  close: () => void
  back: () => void
}) {
  const locale = useContext(DesktopLanguage)
  const labels = syncReviewLabels[locale]
  const [scope, setScope] = useState(context.scope)
  const [targets, setTargets] = useState<SyncTarget[] | null>(null)
  const [projects, setProjects] = useState(context.projects)
  const [review, setReview] = useState<{ target: SyncTarget; snapshot: BaseSyncReview } | null>(
    null,
  )
  const [error, setError] = useState('')
  const [query, setQuery] = useState('')
  const [cursor, setCursor] = useState<string | null>(null)
  const [revision, setRevision] = useState(0)
  const busy = useRef(false)
  const mounted = useRef(true)
  useEffect(() => {
    mounted.current = true
    return () => {
      mounted.current = false
    }
  }, [])
  const input = useRef<HTMLInputElement>(null)
  const buttons = useRef<Array<HTMLButtonElement | null>>([])
  useEffect(() => {
    let active = true
    input.current?.focus()
    if (scope) {
      void loadSyncTargets(scope, scope === context.scope)
        .then((entries) => {
          if (!active) return
          const rows = includeStoppedTargets(scope, entries ?? [], localStorage)
          if (entries || rows.length) setTargets(rows)
          else if (scope === context.scope && projects.length) setScope(undefined)
          else setError(desktopText(locale, 'git_panel.not_a_repository'))
        })
        .catch((cause) => {
          if (active) setError(cause instanceof Error ? cause.message : 'Could not load branches.')
        })
    } else {
      for (const project of context.projects) {
        void probeProject(project)
          .then((status) => {
            if (active)
              setProjects((rows) =>
                rows.map((row) => (row.id === project.id ? { ...row, status } : row)),
              )
          })
          .catch(() => {})
      }
    }
    return () => {
      active = false
    }
  }, [scope, revision, context, locale])
  const needle = query.trim().toLowerCase()
  const rows: Choice[] = review
    ? [
        { id: 'cancel', label: desktopText(locale, 'common.cancel'), detail: review.target.cwd },
        {
          id: 'acknowledge',
          label: labels.confirm,
          detail: review.target.branch + ' · ' + review.snapshot.head.slice(0, 12),
          target: review.target,
        },
      ]
    : scope
      ? (targets ?? [])
          .filter(
            (t) =>
              t.branch.toLowerCase().includes(needle) || t.upstream.toLowerCase().includes(needle),
          )
          .map((target) => ({
            id: target.cwd,
            label: target.review
              ? labels.review + ' · ' + target.branch
              : target.current
                ? desktopText(locale, 'sync_branch.current')
                : target.branch,
            detail: target.review
              ? target.upstream
              : target.current
                ? target.branch
                : target.upstream,
            target,
          }))
      : syncProjectOrder(projects, needle).map((project) => ({
          id: project.id,
          label: project.name,
          detail: [
            project.remoteOwner === undefined
              ? abbreviateHomePath(project.cwd, context.home)
              : project.cwd,
            project.host,
            project.selected && desktopText(locale, 'command_palette.current'),
          ]
            .filter(Boolean)
            .join(' · '),
          project,
        }))
  const index = syncChoiceIndex(rows, cursor)
  const selected = rows[index]?.id
  useEffect(() => {
    if (selected) {
      setCursor(selected)
      buttons.current[index]?.scrollIntoView({ block: 'nearest' })
    }
  }, [selected, index])
  async function activate(row: Choice, keepOpen = false) {
    if (busy.current) return
    if (review && !row.target) {
      setReview(null)
      setCursor(null)
      return
    }
    let owner = row.project ?? scope
    if (!owner || !owner.current()) return context.notify('The selected checkout changed.')
    busy.current = true
    let started = false
    try {
      if (row.project?.resolveOwner) {
        const remoteOwner = await row.project.resolveOwner()
        if (!remoteOwner || !owner.current()) throw new Error('The remote checkout changed.')
        owner = { ...owner, remoteOwner }
      }
      if (row.target?.review) {
        const selectedOwner = owner
        const snapshot = await reviewBaseSync(
          { ...owner, current: () => mounted.current && selectedOwner.current() },
          row.target,
          localStorage,
          review?.snapshot,
        )
        if (review) {
          close()
          context.refresh()
          context.notify(labels.dismissed)
        } else {
          setReview({ target: row.target, snapshot })
          setCursor('cancel')
          setQuery('')
        }
        return
      }
      const stopped = pickerConflict(owner, row.target?.cwd ?? owner.cwd, localStorage)
      if (row.target?.recovery && row.target.recovery !== stopped?.record)
        return context.notify('The selected sync conflict changed.')
      if (stopped) {
        close()
        context.recover(stopped, 'saved')
        return
      }
      if (row.project && !keepOpen) {
        setScope(owner)
        setQuery('')
        setCursor(null)
        setTargets(null)
        setError('')
        return
      }
      let target = row.target
      if (row.project) {
        const status = row.project.status ?? (await probeProject(row.project))
        if (!status?.current || !status.upstream) throw new Error('This branch has no upstream.')
        target = {
          cwd: owner.cwd,
          branch: status.current,
          upstream: status.upstream.name,
          current: false,
        }
      }
      if (!target) return
      started = true
      if (!keepOpen) close()
      context.notify(desktopText(locale, 'sync_branch.syncing', { branch: target.branch }))
      const result = await syncCheckout(owner, target, context.merge, localStorage)
      if (result)
        context.notify(desktopText(locale, 'sync_branch.synced', { branch: target.branch }))
      else {
        const conflict = pickerConflict(owner, target.cwd, localStorage)
        if (!conflict)
          return context.notify('Sync stopped. Reconnect to the checkout to review conflicts.')
        if (keepOpen) close()
        context.recover(conflict, 'new')
      }
    } catch (cause) {
      if (!mounted.current && row.target?.review) return
      if (row.target?.review) {
        setReview(null)
        setRevision((n) => n + 1)
      }
      context.notify(cause instanceof Error ? cause.message : 'Could not sync branch.')
    } finally {
      busy.current = false
      if (started) context.refresh()
      if (started && keepOpen) setRevision((n) => n + 1)
    }
  }
  const placeholder = review
    ? labels.review + ' · ' + review.target.upstream
    : desktopText(
        locale,
        scope ? 'input.search_branches' : 'command_palette.sync_branch_project_placeholder',
      )
  return (
    <div className={styles.overlay} onClick={close}>
      <section
        role="dialog"
        aria-modal="true"
        aria-label={desktopText(locale, 'a11y.sync_branch')}
        className={scope ? styles.card : styles.projects}
        onClick={(event) => event.stopPropagation()}
        onKeyDown={(event) => {
          const action = paletteKey(
            event,
            event.nativeEvent.isComposing,
            Infinity,
            index,
            rows.length,
          )
          if (action === null) return
          event.preventDefault()
          event.stopPropagation()
          if (event.repeat && event.key === 'Enter') return
          if (action === 'dismiss') {
            if (scope) close()
            else back()
          } else if (typeof action === 'number') setCursor(rows[action]?.id ?? null)
          else if (
            rows[index] &&
            (action === 'confirm' || (!scope && event.key === 'Enter' && event.shiftKey))
          )
            void activate(rows[index]!, event.shiftKey)
        }}
      >
        <Input
          ref={input}
          autoFocus
          className={styles.input}
          aria-label={placeholder}
          placeholder={placeholder}
          readOnly={!!review}
          value={query}
          onValueChange={(value) => {
            setQuery(value)
            setCursor(null)
          }}
          aria-controls="sync-results"
          aria-activedescendant={selected ? 'sync-row-' + index : undefined}
        />
        <div role="listbox" id="sync-results" className={styles.list}>
          {rows.map((row, i) => {
            const upstream = row.project?.status?.upstream
            return (
              <Row
                type="button"
                role="option"
                tabIndex={-1}
                key={row.id}
                id={'sync-row-' + i}
                aria-selected={i === index}
                ref={(node) => {
                  buttons.current[i] = node
                }}
                onMouseEnter={() => setCursor(row.id)}
                onClick={() => void activate(row)}
              >
                <GitActionIcon name="branch" size={13} />
                <span className={styles.name}>{row.label}</span>
                <span className={styles.detail}>{row.detail}</span>
                {upstream && (upstream.behind > 0 || upstream.ahead > 0) && (
                  <span className={styles.counts}>
                    <BranchCounts upstream={upstream} picker />
                  </span>
                )}
              </Row>
            )
          })}
          {!rows.length && (
            <div className={styles.empty} role={error ? 'alert' : 'status'}>
              {error ||
                (!scope
                  ? desktopText(locale, 'command_palette.no_projects')
                  : !targets
                    ? desktopText(locale, 'sync_branch.loading')
                    : desktopText(locale, 'sync_branch.no_results'))}
              {!scope && !error && (
                <span>{desktopText(locale, 'command_palette.no_sync_projects_hint')}</span>
              )}
              {scope && targets && !error && (
                <span>{desktopText(locale, 'sync_branch.no_results_hint')}</span>
              )}
            </div>
          )}
        </div>
      </section>
    </div>
  )
}
