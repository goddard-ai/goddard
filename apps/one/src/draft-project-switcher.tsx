import { proxy, ref, useSnapshot } from 'onyxia/valtio'
import { Input } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useEffect, useRef, useState } from 'react'
import { TemporaryChatIcon } from './incognito-chip'
import { PickerIcon } from './picker-icon'
import {
  advanceCursor,
  draftProjectChoices,
  filterCursor,
  projectCursor,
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
  draft: DraftShortcut
  choices: SwitchChoices
  cursor: ProjectCursor
  previous: HTMLElement | null
}

function switcherState() {
  return proxy<{ current: Visit | null }>({ current: null })
}

export function useDraftProjectSwitcher(selectedKey: string | null, temporary: () => void) {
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
  function open(sources: ProjectSource[]) {
    const draft = binding.current
    if (!draft?.current()) return false
    const options = projectOptions(sources, draft.client, draft.projectId, true)
    const key = options.find(
      (row) => row.source.client === draft.client && row.project.id === draft.projectId,
    )?.key
    const choices = draftProjectChoices(options, history.current, key ?? '')
    update({
      draft,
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
    function keydown(raw: Event) {
      const event = raw as KeyboardEvent
      const visit = active.current
      if (!visit || event.defaultPrevented || event.isComposing) return
      const { choices, cursor } = visit
      const chord =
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
      const reverse = chord ? event.shiftKey : key === 'ArrowUp' || key === 'ArrowLeft'
      update({ ...visit, cursor: advanceCursor(choices, cursor, reverse, chord || event.metaKey) })
    }
    function keyup(raw: Event) {
      const cursor = active.current?.cursor
      if (cursor?.cycling && !(raw as KeyboardEvent).metaKey) finish(cursor.rows[cursor.index])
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
  function edit(query: string) {
    const visit = active.current
    if (visit && !visit.cursor.cycling)
      update({ ...visit, cursor: filterCursor(visit.choices, visit.cursor, query) })
  }
  return {
    binding,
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
  cursor,
  edit,
  finish,
  highlight,
}: {
  cursor: ProjectCursor
  edit: (query: string) => void
  finish: (row?: SwitchRow) => void
  highlight: (index: number) => void
}) {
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
  const first = rows.findIndex((row) => row.option)
  const label = 'Search directories to create a new task in…'
  return (
    <div className={styles.overlay} onClick={() => finish()}>
      <section
        className={styles.card}
        role="dialog"
        aria-modal="true"
        aria-label={label}
        onClick={(event) => event.stopPropagation()}
      >
        <Input
          ref={input}
          className={styles.input}
          value={query}
          onValueChange={edit}
          placeholder={label}
          aria-label={label}
        />
        <div className={styles.switchList} role="listbox" aria-label="Projects">
          {!rows.length && <div className={styles.heading}>No matching tasks or commands</div>}
          {rows.map((row, i) => (
            <div key={row.key}>
              {i === first && (
                <div className={styles.heading}>{query.trim() ? 'Project' : 'Recently used'}</div>
              )}
              <Row
                type="button"
                role="option"
                aria-selected={index === i}
                ref={(element) => {
                  buttons.current[i] = element
                }}
                onMouseMove={() => highlight(i)}
                onClick={() => finish(row)}
              >
                {row.key === 'temporary' ? (
                  <TemporaryChatIcon />
                ) : row.key === 'chat' ? (
                  <PickerIcon icon="plus" size={14} />
                ) : null}
                <span className={styles.name}>{row.label}</span>
                {row.path && <span className={styles.path}>{row.path}</span>}
              </Row>
            </div>
          ))}
        </div>
      </section>
    </div>
  )
}
