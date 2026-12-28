import { prioritizeCodeProjects } from './code-block-directory'
import type { AgentSession, WakuClient } from '@waku/client'
import { fuzzyScore } from '@waku/client/fuzzy-search'
import { Input } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useContext, useEffect, useRef, useState } from 'react'
import type { FinderProject } from './finder-project-switcher'
import {
  discoverProjectScripts,
  projectScriptLocations,
  type ProjectScript,
  type ScriptLocation,
} from './project-scripts'
import { orderScripts, type readScriptHistory } from './project-script-history'
import { DesktopLanguage, desktopText } from './desktop-language'
import { abbreviateHomePath } from './home-path'
import { paletteKey } from './palette-navigation'
import { PickerIcon } from './picker-icon'
import { InboxIcon } from './github-inbox-icons'
import styles from './command-palette.style'
import layout from './project-script-picker.style'

type Choice =
  | { kind: 'project' }
  | { kind: 'script'; project: FinderProject }
  | { kind: 'custom'; project: FinderProject }
  | { kind: 'location'; project: FinderProject; script: ProjectScript }

type Icon = 'folder' | 'branch' | 'terminal' | 'package' | 'wrench'
function ScriptIcon({ icon }: { icon: Icon }) {
  if (icon === 'folder' || icon === 'branch') return <PickerIcon icon={icon} size={14} />
  if (icon === 'wrench') return <InboxIcon name="wrench" />
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      stroke="currentColor"
      strokeWidth="2"
      fill="none"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {icon === 'terminal' ? (
        <path d="m4 17 6-6-6-6m8 14h8" />
      ) : (
        <path d="m12 2 9 5v10l-9 5-9-5V7zM3 7l9 5 9-5M12 12v10M7.5 4.5l9 5" />
      )}
    </svg>
  )
}
const Row = createButton(() => styles.row)

export function ProjectScriptPicker({
  client,
  projects,
  code,
  selected,
  sessions,
  home,
  history,
  back,
  close,
  run,
}: {
  client: WakuClient
  code?: { candidates: string[]; choose(project: FinderProject): void }
  projects: readonly FinderProject[]
  selected?: AgentSession
  sessions: readonly AgentSession[]
  home: string | null
  history: ReturnType<typeof readScriptHistory>
  back(): void
  close(): void
  run(project: FinderProject, script: ProjectScript | string, location: ScriptLocation): void
}) {
  const locale = useContext(DesktopLanguage)
  const [choice, setChoice] = useState<Choice>({ kind: 'project' })
  const [query, setQuery] = useState('')
  const [cursor, setCursor] = useState<string>()
  const [scripts, setScripts] = useState<ProjectScript[]>([])
  const [locations, setLocations] = useState<ScriptLocation[]>([])
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState('')
  const input = useRef<HTMLInputElement>(null)
  const buttons = useRef<Array<HTMLButtonElement | null>>([])
  const latest = useRef({ selected, sessions, run, history })
  latest.current = { selected, sessions, run, history }
  function show(next: Choice) {
    setQuery('')
    setCursor(undefined)
    setScripts([])
    setLocations([])
    setError('')
    setLoading(next.kind === 'script' || next.kind === 'location')
    setChoice(next)
  }
  function previous() {
    if (choice.kind === 'project') back()
    else if (choice.kind === 'script') show({ kind: 'project' })
    else show({ kind: 'script', project: choice.project })
  }
  useEffect(() => {
    input.current?.focus()
    if (choice.kind !== 'script' && choice.kind !== 'location') return
    let active = true
    const project = choice.project
    const operation =
      choice.kind === 'script'
        ? discoverProjectScripts(client, project.path).then((items) => {
            if (active) setScripts(orderScripts(items, latest.current.history, project.id))
          })
        : projectScriptLocations(
            client,
            project,
            latest.current.selected,
            latest.current.sessions,
          ).then((items) => {
            if (!active) return
            if (items.length === 1) latest.current.run(project, choice.script, items[0]!)
            else setLocations(items)
          })
    void operation
      .catch((cause) => {
        if (active)
          setError(cause instanceof Error ? cause.message : 'Could not prepare the project script.')
      })
      .finally(() => {
        if (active) setLoading(false)
      })
    return () => {
      active = false
    }
  }, [choice, client])
  const rows: {
    id: string
    label: string
    detail: string
    icon: Icon
    score: number
    pick(): void
  }[] = []
  function add(
    id: string,
    label: string,
    detail: string,
    icon: Icon,
    pick: () => void,
    keywords = '',
  ) {
    const score =
      choice.kind === 'custom' ? 0 : fuzzyScore(query, [label, detail, keywords].join(' '))
    if (score !== null) rows.push({ id, label, detail, icon, score, pick })
  }
  if (choice.kind === 'project') {
    for (const project of code ? prioritizeCodeProjects(projects, code.candidates) : projects)
      add(
        project.id,
        project.name,
        [
          abbreviateHomePath(project.path, home),
          project.id === selected?.project_id && desktopText(locale, 'command_palette.current'),
        ]
          .filter(Boolean)
          .join(' · '),
        'folder',
        () => (code ? code.choose(project) : show({ kind: 'script', project })),
        code ? project.path + ' project run code block' : project.path,
      )
  } else if (choice.kind === 'custom') {
    if (query.trim())
      add('run', desktopText(locale, 'command_palette.run_custom_script'), '', 'terminal', () =>
        run(choice.project, query, { name: '', path: choice.project.path }),
      )
  } else if (choice.kind === 'script') {
    add(
      'custom',
      desktopText(locale, 'command_palette.custom_script'),
      '',
      'terminal',
      () => show({ kind: 'custom', project: choice.project }),
      'custom shell command',
    )
    for (const script of scripts)
      add(
        JSON.stringify([script.source, script.name]),
        script.name,
        script.source + ' · ' + (script.detail || script.command),
        script.source === 'package.json'
          ? 'package'
          : script.source === 'Makefile'
            ? 'wrench'
            : 'terminal',
        () => show({ kind: 'location', project: choice.project, script }),
        script.command + ' script run',
      )
  } else {
    for (const location of locations) {
      const local = location.path === choice.project.path
      const label = local
        ? desktopText(locale, 'command_palette.run_script_local_checkout')
        : location.owner
          ? desktopText(locale, 'command_palette.run_script_task_worktree')
          : location.name
      const detail = [
        !local && location.owner && location.name,
        abbreviateHomePath(location.path, home),
      ]
        .filter(Boolean)
        .join(' · ')
      add(
        location.path,
        label,
        detail,
        local ? 'folder' : 'branch',
        () => run(choice.project, choice.script, location),
        location.path,
      )
    }
  }
  rows.sort((a, b) => b.score - a.score)
  const index = Math.max(
    0,
    rows.findIndex((row) => row.id === cursor),
  )
  const current = rows[index]
  useEffect(() => {
    buttons.current[index]?.scrollIntoView({ block: 'nearest' })
  }, [index, current?.id])
  const placeholder = desktopText(
    locale,
    choice.kind === 'project'
      ? code
        ? 'command_palette.code_block_project_placeholder'
        : 'command_palette.run_script_project_placeholder'
      : choice.kind === 'custom'
        ? 'command_palette.custom_script_placeholder'
        : choice.kind === 'script'
          ? 'command_palette.run_script_placeholder'
          : 'command_palette.run_script_worktree_placeholder',
  )
  return (
    <div className={styles.overlay} onClick={close}>
      <section
        role="dialog"
        aria-modal="true"
        aria-label={code ? placeholder : desktopText(locale, 'command_palette.run_script')}
        className={styles.dialog}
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
          if (action === 'dismiss') previous()
          else if (typeof action === 'number') setCursor(rows[action]?.id)
          else if (action === 'confirm' && !event.repeat) current?.pick()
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
            setCursor(undefined)
          }}
          aria-controls="script-results"
          aria-activedescendant={current ? 'script-row-' + index : undefined}
        />
        <div className={styles.list} id="script-results" role="listbox" aria-busy={loading}>
          {rows.map((row, i) => (
            <Row
              key={row.id}
              type="button"
              tabIndex={-1}
              role="option"
              id={'script-row-' + i}
              aria-selected={i === index}
              ref={(button) => {
                buttons.current[i] = button
              }}
              onMouseEnter={() => setCursor(row.id)}
              onClick={row.pick}
            >
              <span className={layout.line}>
                <ScriptIcon icon={row.icon} />
                <span className={layout.label}>{row.label}</span>
                {row.detail && <span className={styles.detail}>{row.detail}</span>}
              </span>
            </Row>
          ))}
          {error ? (
            <div className={styles.empty} role="alert">
              {error}
            </div>
          ) : loading ? (
            <div className={styles.empty} role="status">
              {desktopText(
                locale,
                choice.kind === 'location'
                  ? 'command_palette.loading_worktrees'
                  : 'command_palette.loading_scripts',
              )}
            </div>
          ) : !rows.length && choice.kind !== 'custom' ? (
            <div className={styles.empty}>
              {desktopText(
                locale,
                choice.kind === 'project'
                  ? code
                    ? 'command_palette.no_code_block_projects_hint'
                    : 'command_palette.no_projects'
                  : choice.kind === 'script'
                    ? 'command_palette.no_scripts'
                    : 'command_palette.no_results',
              )}
            </div>
          ) : null}
        </div>
      </section>
    </div>
  )
}
