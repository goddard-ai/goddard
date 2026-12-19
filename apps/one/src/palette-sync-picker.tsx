import { useEffect, useRef, useState } from 'react'
import { Input } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { fuzzyScore } from '@waku/client/fuzzy-search'
import { paletteKey } from './palette-navigation'
import {
  loadSyncTargets,
  probeProject,
  syncCheckout,
  syncProjectOrder,
  type SyncProject,
  type SyncScope,
  type SyncTarget,
} from './palette-sync'
import styles from './palette-sync-picker.style'

export type SyncPickerContext = {
  selectedProject?: string
  scope?: SyncScope
  projects: SyncProject[]
  merge: boolean
  notify: (text: string) => void
  refresh: () => void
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
  const [scope, setScope] = useState(context.scope)
  const [targets, setTargets] = useState<SyncTarget[] | null>(null)
  const [projects, setProjects] = useState(context.projects)
  const [error, setError] = useState('')
  const [query, setQuery] = useState('')
  const [cursor, setCursor] = useState<string | null>(null)
  const [revision, setRevision] = useState(0)
  const busy = useRef(false)
  const input = useRef<HTMLInputElement>(null)
  const buttons = useRef<Array<HTMLButtonElement | null>>([])
  useEffect(() => {
    let active = true
    input.current?.focus()
    if (scope) {
      void loadSyncTargets(scope, scope === context.scope).then(
        (entries) => {
          if (!active) return
          if (entries) setTargets(entries)
          else if (scope === context.scope && projects.length) setScope(undefined)
          else setError('Not a Git repository')
        },
        (cause) => {
          if (active) setError(cause instanceof Error ? cause.message : 'Could not load branches.')
        },
      )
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
  }, [scope, revision, context])
  const needle = query.trim().toLowerCase()
  const rows: Choice[] = scope
    ? (targets ?? [])
        .filter(
          (t) =>
            t.branch.toLowerCase().includes(needle) || t.upstream.toLowerCase().includes(needle),
        )
        .map((target) => ({
          id: target.cwd,
          label: target.current ? 'Current branch' : target.branch,
          detail: target.current ? target.branch : target.upstream,
          target,
        }))
    : syncProjectOrder(projects)
        .filter(
          (p) => !needle || fuzzyScore(needle, p.name + ' ' + p.cwd + ' ' + (p.host ?? '')) != null,
        )
        .map((project) => ({
          id: project.id,
          label: project.name,
          detail: [project.cwd, project.host, project.selected && 'Current']
            .filter(Boolean)
            .join(' · '),
          project,
        }))
  const index = Math.max(
    0,
    rows.findIndex((row) => row.id === cursor),
  )
  const selected = rows[index]?.id
  useEffect(() => {
    if (selected) {
      setCursor(selected)
      buttons.current[index]?.scrollIntoView({ block: 'nearest' })
    }
  }, [selected, index])
  async function activate(row: Choice, keepOpen = false) {
    if (busy.current) return
    if (row.project && !keepOpen) {
      setScope(row.project)
      setQuery('')
      setCursor(null)
      setTargets(null)
      setError('')
      return
    }
    const owner = row.project ?? scope
    if (!owner || !owner.current()) return context.notify('The selected checkout changed.')
    busy.current = true
    try {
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
      if (!keepOpen) close()
      context.notify('Syncing ' + target.branch + '…')
      const result = await syncCheckout(owner, target, context.merge, localStorage)
      context.notify(
        result
          ? 'Synced ' + target.branch
          : 'Git conflict in ' + target.cwd + '. Open Git there to recover.',
      )
    } catch (cause) {
      context.notify(cause instanceof Error ? cause.message : 'Could not sync branch.')
    } finally {
      busy.current = false
      context.refresh()
      if (keepOpen) setRevision((n) => n + 1)
    }
  }
  const placeholder = scope ? 'Search branches' : 'Select a project to sync…'
  return (
    <div className={styles.overlay} onClick={close}>
      <section
        role="dialog"
        aria-modal="true"
        aria-label="Sync branch"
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
                <svg
                  width="13"
                  height="13"
                  viewBox="0 0 24 24"
                  stroke="currentColor"
                  fill="none"
                  strokeWidth="2"
                  strokeLinecap="round"
                  aria-hidden="true"
                >
                  <path d="M6 3v12m12-6a9 9 0 0 1-9 9" />
                  <circle cx="6" cy="18" r="3" />
                  <circle cx="18" cy="6" r="3" />
                </svg>
                <span className={styles.name}>{row.label}</span>
                <span className={styles.detail}>{row.detail}</span>
                {upstream && (
                  <span>
                    {upstream.ahead} ahead · {upstream.behind} behind
                  </span>
                )}
              </Row>
            )
          })}
          {!rows.length && (
            <div className={styles.empty} role={error ? 'alert' : 'status'}>
              {error ||
                (!scope
                  ? 'No matching projects'
                  : !targets
                    ? 'Loading branches…'
                    : 'No branches with a tracking branch')}
              {scope && targets && !error && (
                <span>Only branches checked out in a working tree can be synced</span>
              )}
            </div>
          )}
        </div>
      </section>
    </div>
  )
}
