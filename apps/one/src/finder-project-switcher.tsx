import { DesktopLanguage, desktopText } from './desktop-language'
import { DestinationSwitcher } from './draft-project-switcher'
import type { Project } from '@waku/client'
import type { DaemonOwner } from './daemon-routing'
import { Input } from 'one/ui'
import { useContext, useEffect, useMemo, useRef, useState } from 'react'
import { fileFinderSelection } from './file-finder-navigation'
import { rankFinderProjects } from './file-finder-search'
import styles from './finder-project-switcher.style'

export type FinderProject = Pick<Project, 'id' | 'name' | 'path'> & {
  owner: DaemonOwner
  recent: number
  createdAt?: number
  hostIdentity?: object
  taskTarget?: 'directory' | 'projectless'
}

function projectKey(project: FinderProject) {
  return JSON.stringify([project.owner, project.id])
}

type PickerProps = {
  projects: readonly FinderProject[]
  purpose?: 'files' | 'terminal' | 'task' | 'incognito'
  title?: string
  error?: string | null
  connecting: boolean
  onClose(): void
  onSelect(project: FinderProject): void
  onBrowse?(): void
  browseLabel?: string
  history?: readonly string[]
}

export function FinderProjectSwitcher(props: PickerProps) {
  if (props.history && (props.purpose === 'files' || props.purpose === 'terminal')) {
    return <DestinationSwitcher {...props} purpose={props.purpose} history={props.history} />
  }
  return <SearchPicker {...props} />
}

function SearchPicker({
  projects,
  purpose = 'files',
  title,
  error,
  connecting,
  onClose,
  onSelect,
  onBrowse,
  browseLabel,
}: PickerProps) {
  const locale = useContext(DesktopLanguage)
  const label =
    title ??
    (purpose === 'incognito'
      ? desktopText(locale, 'command_palette.new_incognito_task_in')
      : purpose === 'task'
        ? desktopText(locale, 'command_palette.new_task_in')
        : purpose === 'terminal'
          ? desktopText(locale, 'project_switcher.terminal_placeholder')
          : desktopText(locale, 'file_finder.project_placeholder'))
  const [query, setQuery] = useState('')
  const [selectedKey, setSelectedKey] = useState<string | null>(null)
  const rows = useRef<Array<HTMLButtonElement | null>>([])
  const results = useMemo(() => rankFinderProjects(projects, query), [projects, query])
  const index = Math.max(
    0,
    results.findIndex((project) => projectKey(project) === selectedKey),
  )
  const selected = results[index]
  useEffect(() => {
    if (selected && projectKey(selected) !== selectedKey) setSelectedKey(projectKey(selected))
  }, [selected, selectedKey])
  useEffect(() => {
    if (results.length) rows.current[index]?.scrollIntoView({ block: 'nearest' })
  }, [index, results])
  return (
    <div className={styles.overlay} onClick={onClose}>
      <section
        role="dialog"
        aria-modal="true"
        aria-label={label}
        className={styles.card}
        onClick={(event) => event.stopPropagation()}
        onKeyDown={(event) => {
          if (event.key === 'Escape') {
            event.preventDefault()
            event.stopPropagation()
            onClose()
            return
          }
          const next = fileFinderSelection(
            {
              key: event.key,
              ctrlKey: event.ctrlKey,
              metaKey: event.metaKey,
              altKey: event.altKey,
              shiftKey: event.shiftKey,
              isComposing: event.nativeEvent.isComposing,
            },
            index,
            results.length,
          )
          if (next !== null) {
            event.preventDefault()
            event.stopPropagation()
            setSelectedKey(results[next] ? projectKey(results[next]) : null)
          } else if (
            !connecting &&
            event.key === 'Enter' &&
            !event.nativeEvent.isComposing &&
            !(event.target as HTMLElement | null)?.closest('button') &&
            selected
          ) {
            event.preventDefault()
            onSelect(selected)
          }
        }}
      >
        <Input
          autoFocus
          className={styles.input}
          aria-label={label}
          placeholder={title ? title + '…' : label}
          value={query}
          onValueChange={(value) => {
            setQuery(value)
            setSelectedKey(null)
          }}
        />
        <div
          role="listbox"
          aria-label={desktopText(locale, 'command_palette.projects')}
          className={styles.list}
        >
          {results.length > 0 && (
            <div className={styles.heading}>
              {desktopText(
                locale,
                query.trim() ? 'command_palette.project' : 'project_switcher.recently_used',
              )}
            </div>
          )}
          {results.map((project, position) => (
            <button
              ref={(element) => {
                rows.current[position] = element
              }}
              key={projectKey(project)}
              type="button"
              disabled={connecting}
              role="option"
              aria-selected={position === index}
              className={styles.row}
              onMouseEnter={() => setSelectedKey(projectKey(project))}
              onClick={() => onSelect(project)}
            >
              <span className={styles.name}>{project.name}</span>
              <span className={styles.path}>{project.path}</span>
            </button>
          ))}
          {!results.length && (
            <div className={styles.heading}>
              {desktopText(locale, 'command_palette.no_results')}
            </div>
          )}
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
        {onBrowse && (
          <button type="button" className={styles.row} onClick={onBrowse}>
            {browseLabel ?? desktopText(locale, 'project.browse_folders')}
          </button>
        )}
      </section>
    </div>
  )
}
