import { draftCycle } from './file-shortcuts'
import { DesktopLanguage, desktopText, type DesktopLocale } from './desktop-language'
import { projectsLocation, restoreProjectsTarget } from './desktop-navigation-history'
import type { GithubProject } from './github-project-owner'
import type { FinderProject } from './finder-project-switcher'
import { proxy, ref, useSnapshot } from 'onyxia/valtio'
import { Input } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useContext, useEffect, useRef, useState } from 'react'
import { TemporaryChatIcon } from './incognito-chip'
import { PickerIcon } from './picker-icon'
import {
  advanceCursor,
  destinationChoices,
  draftProjectChoices,
  filterCursor,
  projectCursor,
  pageProjectChoices,
  releasesPageSwitch,
  recentProjectKeys,
  type ProjectCursor,
  type SwitchChoices,
  type SwitchRow,
} from './draft-project-switch'
import { projectOptions, type ProjectOption, type ProjectSource } from './project-switch'
import styles from './finder-project-switcher.style'
import type { WakuClient } from '@waku/client'

export type DraftShortcut = {
  client: WakuClient
  projectId: string
  current: () => boolean
  choose: (option: ProjectOption | null) => void
  restore: () => void
}
type Visit = {
  cycle: ReturnType<typeof draftCycle>
  draft: DraftShortcut
  choices: SwitchChoices
  cursor: ProjectCursor
  previous: HTMLElement | null
}

function switcherState() {
  return proxy<{ current: Visit | null }>({ current: null })
}

export function useDraftProjectSwitcher(
  selectedKey: string | null,
  locale: DesktopLocale,
  temporary: () => void,
) {
  const binding = useRef<DraftShortcut | null>(null)
  const history = useRef<string[]>([])
  const [active] = useState(switcherState)
  useEffect(() => {
    if (selectedKey) history.current = recentProjectKeys(history.current, selectedKey)
  }, [selectedKey])
  // Keep the cursor synchronous. A second chord and modifier release can
  // arrive before the overlay has mounted or its search input has focus.
  function update(next: Visit | null) {
    // Visits are immutable snapshots. Keep clients and focus handles out of the proxy.
    active.current = next ? ref(next) : null
  }
  function open(sources: ProjectSource[], event: KeyboardEvent) {
    const draft = binding.current
    if (!draft?.current()) return false
    const options = projectOptions(sources, draft.client, draft.projectId, true)
    const key = options.find(
      (row) => row.source.client === draft.client && row.project.id === draft.projectId,
    )?.key
    const choices = draftProjectChoices(options, history.current, key ?? '', locale)
    update({
      draft,
      cycle: draftCycle(event),
      choices,
      cursor: projectCursor(choices),
      previous: document.activeElement as HTMLElement | null,
    })
    return true
  }
  function finish(row?: SwitchRow) {
    const visit = active.current
    if (!visit) return
    update(null)
    if (!visit.draft.current()) return
    if (!row) {
      if (visit.previous) visit.previous.focus()
      else visit.draft.restore()
      return
    }
    visit.draft.restore()
    if (row.key === 'temporary') temporary()
    else visit.draft.choose(row.option ?? null)
  }
  useEffect(() => {
    if (active.current && !active.current.draft.current()) update(null)
  })
  useProjectKeys(active, update, finish)
  function edit(query: string) {
    const visit = active.current
    if (visit && !visit.cursor.cycling)
      update({ ...visit, cursor: filterCursor(visit.choices, visit.cursor, query) })
  }
  return {
    binding,
    cancel: () => finish(),
    history,
    open,
    overlay: (
      <DraftProjectSwitcher
        active={active}
        edit={edit}
        finish={finish}
        highlight={(index) => {
          const visit = active.current
          if (visit && index !== visit.cursor.index)
            update({ ...visit, cursor: { ...visit.cursor, index } })
        }}
      />
    ),
  }
}

function useProjectKeys<
  T extends {
    choices: SwitchChoices
    cursor: ProjectCursor
    cycle?: ReturnType<typeof draftCycle>
  },
>(
  active: { current: T | null },
  update: (next: T | null) => void,
  finish: (row?: SwitchRow) => void,
  page = false,
) {
  useEffect(() => {
    function keydown(raw: Event) {
      const event = raw as KeyboardEvent
      const visit = active.current
      if (!visit || event.defaultPrevented || event.isComposing) return
      const { choices, cursor } = visit
      const direction = visit.cycle?.direction(event)
      const chord = visit.cycle
        ? !!direction
        : !page &&
          event.metaKey &&
          !event.altKey &&
          !event.ctrlKey &&
          (event.code === 'KeyN' || event.key.toLowerCase() === 'n')
      const key = event.key
      const arrow =
        ['ArrowUp', 'ArrowDown'].includes(key) ||
        (cursor.cycling && ['ArrowLeft', 'ArrowRight'].includes(key))
      if (!chord && !arrow && !['Escape', 'Enter', 'Home', 'End'].includes(key)) return
      event.preventDefault()
      event.stopPropagation()
      if (key === 'Escape') return finish()
      if (key === 'Enter') {
        const row = cursor.rows[cursor.index]
        if (row && !event.repeat) finish(row)
        return
      }
      if (key === 'Home' || key === 'End') {
        update({
          ...visit,
          cursor: { ...cursor, index: key === 'Home' ? 0 : Math.max(0, cursor.rows.length - 1) },
        })
        return
      }
      const reverse = chord
        ? visit.cycle
          ? direction === 'reverse'
          : event.shiftKey
        : key === 'ArrowUp' || key === 'ArrowLeft'
      update({
        ...visit,
        cursor: advanceCursor(
          choices,
          cursor,
          reverse,
          chord || (visit.cycle?.held(event) ?? event.metaKey),
        ),
      })
    }
    function keyup(raw: Event) {
      const cursor = active.current?.cursor
      const event = raw as KeyboardEvent
      const cycle = active.current?.cycle
      if (
        cursor?.cycling &&
        (page ? releasesPageSwitch(event) : cycle ? !cycle.held(event) : !event.metaKey)
      )
        finish(cursor.rows[cursor.index])
    }
    const blur = () => {
      if (active.current) update(null)
    }
    document.addEventListener('keydown', keydown, true)
    document.addEventListener('keyup', keyup, true)
    window.addEventListener('blur', blur)
    return () => {
      document.removeEventListener('keydown', keydown, true)
      document.removeEventListener('keyup', keyup, true)
      window.removeEventListener('blur', blur)
    }
  })
}

type PageVisit = {
  origin: GithubProject
  choices: SwitchChoices
  cursor: ProjectCursor
  previous: HTMLElement | null
}

function pageSwitcherState() {
  return proxy<{ current: PageVisit | null }>({ current: null })
}

export function usePageProjectSwitcher(
  project: GithubProject | undefined,
  projects: readonly GithubProject[],
  choose: (key: string) => void,
) {
  const [active] = useState(pageSwitcherState)
  function update(next: PageVisit | null) {
    active.current = next ? ref(next) : null
  }
  function current(visit: PageVisit) {
    return project && restoreProjectsTarget(projectsLocation(visit.origin), true, [project])
  }
  useEffect(() => {
    if (active.current && !current(active.current)) update(null)
  }, [project])
  function cycle(recent: Iterable<string>) {
    if (!project) return
    const visit = active.current
    if (visit && current(visit)) {
      update({ ...visit, cursor: advanceCursor(visit.choices, visit.cursor, false, true) })
      return
    }
    const choices = pageProjectChoices(projects, project.key, recent)
    update({
      origin: project,
      choices,
      cursor: { ...projectCursor(choices), cycling: true },
      previous: document.activeElement as HTMLElement | null,
    })
  }
  function finish(row?: SwitchRow) {
    const visit = active.current
    if (!visit) return
    update(null)
    if (!current(visit)) return
    const target = row?.page && restoreProjectsTarget(projectsLocation(row.page), true, projects)
    if (target && target.key !== visit.origin.key) choose(target.key)
    else visit.previous?.focus()
  }
  useProjectKeys(active, update, finish, true)
  return {
    cycle,
    isOpen: () => !!active.current,
    overlay: project && (
      <PageSwitcherOverlay
        active={active}
        finish={finish}
        highlight={(index) => {
          const visit = active.current
          if (visit && visit.cursor.index !== index)
            update({ ...visit, cursor: { ...visit.cursor, index } })
        }}
      />
    ),
  }
}

function PageSwitcherOverlay({
  active,
  finish,
  highlight,
}: {
  active: ReturnType<typeof pageSwitcherState>
  finish(row?: SwitchRow): void
  highlight(index: number): void
}) {
  const locale = useContext(DesktopLanguage)
  const { current } = useSnapshot(active)
  if (!current) return null
  return (
    <SwitcherList
      label={desktopText(locale, 'sidebar.projects')}
      cursor={current.cursor as ProjectCursor}
      finish={finish}
      highlight={highlight}
    />
  )
}

export function DestinationSwitcher({
  projects,
  history,
  purpose,
  connecting,
  error,
  onClose,
  onSelect,
}: {
  projects: readonly FinderProject[]
  history: readonly string[]
  purpose: 'terminal' | 'files'
  connecting: boolean
  error?: string | null
  onClose: () => void
  onSelect: (project: FinderProject) => void
}) {
  const locale = useContext(DesktopLanguage)
  const [view, setView] = useState(() => {
    const choices = destinationChoices(projects, history, purpose)
    return { choices, cursor: projectCursor(choices) }
  })
  const active = useRef<typeof view | null>(view)
  function update(next: typeof view | null) {
    active.current = next
    if (next) setView(next)
    else onClose()
  }
  function finish(row?: SwitchRow) {
    if (!row) return update(null)
    if (connecting || !row.destination) return
    const visit = active.current
    if (visit?.cursor.cycling) update({ ...visit, cursor: { ...visit.cursor, cycling: false } })
    onSelect(row.destination)
  }
  useProjectKeys(active, update, finish)
  return (
    <SwitcherList
      label={
        purpose === 'terminal'
          ? desktopText(locale, 'project_switcher.terminal_placeholder')
          : desktopText(locale, 'file_finder.project_placeholder')
      }
      cursor={view.cursor}
      finish={finish}
      connecting={connecting}
      error={error}
      edit={(query) => {
        if (!view.cursor.cycling)
          update({ ...view, cursor: filterCursor(view.choices, view.cursor, query) })
      }}
      highlight={(index) => {
        if (index !== view.cursor.index) update({ ...view, cursor: { ...view.cursor, index } })
      }}
    />
  )
}

const Row = createButton(() => styles.row)
function DraftProjectSwitcher({
  active,
  edit,
  finish,
  highlight,
}: {
  active: ReturnType<typeof switcherState>
  edit: (query: string) => void
  finish: (row?: SwitchRow) => void
  highlight: (index: number) => void
}) {
  const { current } = useSnapshot(active)
  if (!current) return null
  return (
    <SwitcherList
      cursor={current.cursor as ProjectCursor}
      edit={edit}
      finish={finish}
      highlight={highlight}
    />
  )
}

function SwitcherList({
  label: customLabel,
  error,
  connecting = false,
  cursor,
  edit,
  finish,
  highlight,
}: {
  label?: string
  error?: string | null
  connecting?: boolean
  cursor: ProjectCursor
  edit?: (query: string) => void
  finish: (row?: SwitchRow) => void
  highlight: (index: number) => void
}) {
  const locale = useContext(DesktopLanguage)
  const label = customLabel ?? desktopText(locale, 'command_palette.new_task_in_placeholder')
  const input = useRef<HTMLInputElement>(null)
  const buttons = useRef<Array<HTMLButtonElement | null>>([])
  const { rows, index, cycling, query } = cursor
  useEffect(() => {
    if (cycling) buttons.current[index]?.focus()
    buttons.current[index]?.scrollIntoView({ block: 'nearest' })
  }, [index, rows, cycling])
  useEffect(() => {
    if (!cycling) input.current?.focus()
  }, [cycling])
  const first = rows.findIndex((row) => row.option || row.destination || row.page)
  return (
    <div className={styles.overlay} onClick={() => finish()}>
      <section
        className={styles.card}
        role="dialog"
        aria-modal="true"
        aria-label={label}
        onClick={(event) => event.stopPropagation()}
      >
        {edit && (
          <Input
            ref={input}
            className={styles.input}
            value={query}
            onValueChange={edit}
            placeholder={label}
            aria-label={label}
          />
        )}
        <div
          className={edit ? styles.switchList : styles.pageList}
          role="listbox"
          aria-label={desktopText(locale, 'command_palette.projects')}
        >
          {!rows.length && (
            <div className={styles.heading}>{desktopText(locale, 'command_palette.no_results')}</div>
          )}
          {rows.map((row, i) => (
            <div key={row.key}>
              {i === first && (
                <div className={styles.heading}>
                  {desktopText(
                    locale,
                    query.trim() ? 'command_palette.project' : 'project_switcher.recently_used',
                  )}
                </div>
              )}
              <Row
                type="button"
                role="option"
                disabled={connecting}
                aria-selected={index === i}
                ref={(element) => {
                  buttons.current[i] = element
                }}
                onMouseMove={() => highlight(i)}
                onClick={() => finish(row)}
              >
                {!row.page && row.key === 'temporary' ? (
                  <TemporaryChatIcon />
                ) : !row.page && row.key === 'chat' ? (
                  <PickerIcon icon="plus" size={14} />
                ) : null}
                <span className={styles.name}>{row.label}</span>
                {row.path && <span className={styles.path}>{row.path}</span>}
              </Row>
            </div>
          ))}
          {connecting && (
            <div role="status" className={styles.heading}>
              {desktopText(locale, 'daemon.phase_connecting')}…
            </div>
          )}
          {error && (
            <div role="alert" className={styles.heading}>
              {error}
            </div>
          )}
        </div>
      </section>
    </div>
  )
}
