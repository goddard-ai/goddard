import type { AgentSession, Project, ProviderKind, ProviderSessionSummary, WakuClient } from '@waku/client'
import { useEffect, useRef, useState } from 'react'
import { FinderProjectSwitcher } from './finder-project-switcher'
import { importProviderSession, providerSessionKey } from './provider-session-import'
import { providers } from './sidebar-model-detail'

export type ProviderResumeSource = {
  id: string
  name?: string
  client: WakuClient
  selected?: AgentSession
  tasks: readonly AgentSession[]
  current(): boolean
  open(task: AgentSession, project: Project | undefined, current: () => boolean): void | Promise<void>
}

type SessionEntry = { id: string; source: ProviderResumeSource; summary: ProviderSessionSummary }

export function ProviderResumePicker({ sources, initial, current, close }: {
  sources: readonly ProviderResumeSource[]
  initial: ProviderKind
  current(): boolean
  close(): void
}) {
  const defaultProvider = initial === 'antigravity' ? 'codex' : initial
  const [provider, setProvider] = useState<ProviderKind>(defaultProvider)
  const [chooseProvider, setChooseProvider] = useState(false)
  const [availability, setAvailability] = useState<Map<string, readonly ProviderKind[]> | null>(null)
  const [entries, setEntries] = useState<SessionEntry[]>([])
  const [loading, setLoading] = useState(true)
  const [importing, setImporting] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const latest = useRef(current)
  latest.current = current
  const mounted = useRef(false)
  const importingRef = useRef(false)

  useEffect(() => {
    mounted.current = true
    let active = true
    void Promise.allSettled(sources.map(async (source) => {
      const reply = await source.client.request({ type: 'getSettings' })
      return [source.id, reply.type === 'settings' ? reply.settings.disabled_providers ?? [] : []] as const
    })).then((results) => {
      if (!active || !latest.current()) return
      const disabled = new Map(results.flatMap((result) => result.status === 'fulfilled' ? [result.value] : []))
      setAvailability(disabled)
      if (sources.every((source) => disabled.get(source.id)?.includes(defaultProvider))) {
        setLoading(false)
        setError(null)
        setChooseProvider(true)
      }
    })
    return () => { active = false; mounted.current = false }
  }, [sources, defaultProvider])

  useEffect(() => {
    if (chooseProvider || !availability) return
    let active = true
    setLoading(true)
    setEntries([])
    setError(null)
    const eligible = sources.filter((source) => source.current() &&
      !availability.get(source.id)?.includes(provider))
    void Promise.allSettled(eligible.map(async (source) => {
      const reply = await source.client.request({ type: 'listProviderSessions', provider, limit: 250 })
      if (reply.type !== 'providerSessions') throw new Error('Could not list provider conversations.')
      if (reply.status === 'unsupported' || reply.status === 'binaryMissing')
        throw new Error(reply.status === 'unsupported' ? 'This provider cannot list saved conversations.' : 'The provider CLI was not found.')
      const imported = new Set(source.tasks.flatMap((task) =>
        task.provider_cursor ? [providerSessionKey(task.provider_cursor)] : []))
      return reply.sessions.flatMap((summary) => {
        const key = providerSessionKey(summary.cursor)
        return imported.has(key) ? [] : [{ id: JSON.stringify([source.id, key]), source, summary }]
      })
    })).then((results) => {
      if (!active || !latest.current()) return
      const found = results.flatMap((result) => result.status === 'fulfilled' ? result.value : [])
        .filter((entry) => entry.source.current())
        .sort((a, b) => b.summary.updated_at - a.summary.updated_at)
      setEntries(found)
      if (!found.length) {
        const failure = results.find((result) => result.status === 'rejected')
        if (failure?.status === 'rejected')
          setError(failure.reason instanceof Error ? failure.reason.message : 'Could not list provider conversations.')
      }
    }).finally(() => {
      if (active) setLoading(false)
    })
    return () => { active = false }
  }, [sources, provider, chooseProvider, availability])

  async function resume({ source, summary }: SessionEntry) {
    if (importingRef.current) return
    importingRef.current = true
    setImporting(true)
    setError(null)
    const current = () => mounted.current && latest.current() && source.current()
    try {
      const result = await importProviderSession(source.client, summary, current, source.selected)
      if (current()) await source.open(result.task, result.project, current)
    } catch (cause) {
      if (mounted.current && latest.current())
        setError(cause instanceof Error ? cause.message : 'Could not resume the conversation.')
    } finally {
      importingRef.current = false
      if (mounted.current) setImporting(false)
    }
  }

  const owner = { kind: 'local' } as const
  return <FinderProjectSwitcher
    key={chooseProvider ? 'provider' : provider}
    title={chooseProvider ? 'Choose a provider' : `Resume ${providers[provider].name} conversation`}
    projects={chooseProvider
      ? (Object.keys(providers) as ProviderKind[]).filter((id) => id !== 'antigravity' &&
          sources.some((source) => !availability?.get(source.id)?.includes(id)))
        .map((id) => ({ id, name: providers[id].name, path: '', owner, recent: 0 }))
      : entries.filter(({ source }) => source.current()).map(({ id, source, summary }) => ({
        id,
        name: summary.title || 'Untitled conversation',
        path: [source.name, summary.cwd, summary.cwd_missing && 'Folder missing'].filter(Boolean).join(' · '),
        owner,
        recent: summary.updated_at,
      }))}
    connecting={importing || (!chooseProvider && loading)}
    error={error}
    onBrowse={chooseProvider || importing ? undefined : () => {
      setError(null)
      setChooseProvider(true)
    }}
    browseLabel="Change provider"
    onClose={close}
    onSelect={(choice) => {
      if (chooseProvider) {
        setProvider(choice.id as ProviderKind)
        setChooseProvider(false)
      } else {
        const entry = entries.find((entry) => entry.id === choice.id)
        if (entry) void resume(entry)
      }
    }}
  />
}
