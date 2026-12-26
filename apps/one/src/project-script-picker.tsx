import type { AgentSession, WakuClient } from '@waku/client'
import { useEffect, useRef, useState } from 'react'
import { FinderProjectSwitcher, type FinderProject } from './finder-project-switcher'
import { discoverProjectScripts, projectScriptLocations, type ProjectScript, type ScriptLocation } from './project-scripts'

type Choice =
  | { kind: 'project' }
  | { kind: 'script'; project: FinderProject }
  | { kind: 'location'; project: FinderProject; script: ProjectScript }

export function ProjectScriptPicker({ client, projects, selected, sessions, close, run }: {
  client: WakuClient
  projects: readonly FinderProject[]
  selected?: AgentSession
  sessions: readonly AgentSession[]
  close(): void
  run(project: FinderProject, script: ProjectScript, location: ScriptLocation): void
}) {
  const [choice, setChoice] = useState<Choice>({ kind: 'project' })
  const [scripts, setScripts] = useState<ProjectScript[]>([])
  const [locations, setLocations] = useState<ScriptLocation[]>([])
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const latest = useRef({ selected, sessions, run })
  latest.current = { selected, sessions, run }
  useEffect(() => {
    if (choice.kind === 'project') return
    let active = true
    setLoading(true)
    setError(null)
    const operation = choice.kind === 'script'
      ? discoverProjectScripts(client, choice.project.path).then((items) => {
        if (active) setScripts(items)
      })
      : projectScriptLocations(client, choice.project, latest.current.selected, latest.current.sessions).then((items) => {
        if (!active) return
        if (items.length === 1) latest.current.run(choice.project, choice.script, items[0]!)
        else setLocations(items)
      })
    void operation.catch((cause) => {
      if (active) setError(cause instanceof Error ? cause.message : 'Could not prepare the project script.')
    }).finally(() => {
      if (active) setLoading(false)
    })
    return () => { active = false }
  }, [client, choice])

  const rows = (items: readonly { name: string; path: string }[]): FinderProject[] =>
    items.map((item, index) => ({ ...item, id: String(index), recent: 0, owner: { kind: 'local' } }))
  return <FinderProjectSwitcher
    key={choice.kind}
    title={choice.kind === 'project' ? 'Run project script'
      : choice.kind === 'script' ? 'Choose a script' : 'Choose where to run the script'}
    projects={choice.kind === 'project' ? projects : choice.kind === 'script'
      ? rows(scripts.map((script) => ({ name: script.name, path: script.source + ' · ' + (script.detail || script.command) })))
      : rows(locations)}
    connecting={loading}
    error={error}
    onClose={() => {
      if (choice.kind === 'project') close()
      else {
        setScripts([])
        setLocations([])
        setLoading(false)
        setError(null)
        setChoice(choice.kind === 'location' ? { kind: 'script', project: choice.project } : { kind: 'project' })
      }
    }}
    onSelect={(picked) => {
      if (choice.kind === 'project') setChoice({ kind: 'script', project: picked })
      else if (choice.kind === 'script') {
        const script = scripts[Number(picked.id)]
        if (script) setChoice({ kind: 'location', project: choice.project, script })
      } else {
        const location = locations[Number(picked.id)]
        if (location) run(choice.project, choice.script, location)
      }
    }}
  />
}
