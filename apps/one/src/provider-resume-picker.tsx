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
  const [availability, setAvailability] = useState(new Map<string, readonly ProviderKind[]>())
  const [entries, setEntries] = useState<SessionEntry[]>([])
  const [loading, setLoading] = useState(true)
  const [importing, setImporting] = useState(false)
  const [listError, setListError] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  const latest = useRef(current)
  latest.current = current
  const mounted = useRef(false)
  const importingRef = useRef(false)

  useEffect(() => {
    mounted.current = true
    return () => { mounted.current = false }
  }, [])

  useEffect(() => {
    if (chooseProvider) return
    let active = true
    const eligible = sources.filter((source) => source.current())
    const disabled = new Map<string, readonly ProviderKind[]>()
    setLoading(true)
    setEntries([])
    setListError(null)
    void Promise.allSettled(eligible.map(async (source) => {
      const settings = await source.client.request({ type: 'getSettings' }).catch(() => null)
      if (!active || !latest.current() || !source.current()) return
      if (settings?.type === 'settings') {
        const providers = settings.settings.disabled_providers ?? []
        disabled.set(source.id, providers)
        if (providers.includes(provider)) return
      }
      const reply = await source.client.request({ type: 'listProviderSessions', provider, limit: 250 })
      if (!active || !latest.current() || !source.current()) return
      if (reply.type !== 'providerSessions') throw new Error('Could not list provider conversations.')
      if (reply.status === 'unsupported' || reply.status === 'binaryMissing')
        throw new Error(reply.status === 'unsupported' ? 'This provider cannot list saved conversations.' : 'The provider CLI was not found.')
      const imported = new Set(source.tasks.flatMap((task) =>
        task.provider_cursor ? [providerSessionKey(task.provider_cursor)] : []))
      const found = reply.sessions.flatMap((summary) => {
        const key = providerSessionKey(summary.cursor)
        return imported.has(key) ? [] : [{ id: JSON.stringify([source.id, key]), source, summary }]
      })
      setEntries((previous) => [...previous, ...found])
    })).then((results) => {
      if (!active || !latest.current()) return
      setAvailability(disabled)
      setLoading(false)
      if (eligible.length && eligible.every((source) => disabled.get(source.id)?.includes(provider))) {
        setChooseProvider(true)
        return
      }
      const failure = results.find((result) => result.status === 'rejected')
      if (failure?.status === 'rejected')
        setListError(failure.reason instanceof Error ? failure.reason.message : 'Could not list provider conversations.')
    })
    return () => { active = false }
  }, [sources, provider, chooseProvider])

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

  const visibleEntries = entries
    .filter(({ source }) => source.current())
    .sort((a, b) => b.summary.updated_at - a.summary.updated_at || a.id.localeCompare(b.id))
  const owner = { kind: 'local' } as const
  return <FinderProjectSwitcher
    key={chooseProvider ? 'provider' : provider}
    title={chooseProvider ? 'Choose a provider' : `Resume ${providers[provider].name} conversation`}
    projects={chooseProvider
      ? (Object.keys(providers) as ProviderKind[]).filter((id) => id !== 'antigravity' &&
          sources.some((source) => !availability.get(source.id)?.includes(id)))
        .map((id) => ({ id, name: providers[id].name, path: '', owner, recent: 0 }))
      : visibleEntries.map(({ id, source, summary }) => ({
        id,
        name: summary.title || 'Untitled conversation',
        path: [source.name, summary.cwd, summary.cwd_missing && 'Folder missing'].filter(Boolean).join(' · '),
        owner,
        recent: summary.updated_at,
      }))}
    connecting={importing || (!chooseProvider && loading && !visibleEntries.length)}
    error={error ?? (!chooseProvider && !visibleEntries.length ? listError : null)}
    onBrowse={chooseProvider || importing ? undefined : () => {
      setError(null)
      setChooseProvider(true)
    }}
    browseLabel="Change provider"
    onClose={close}
    onSelect={(choice) => {
      if (chooseProvider) {
        setEntries([])
        setListError(null)
        setLoading(true)
        setProvider(choice.id as ProviderKind)
        setChooseProvider(false)
      } else {
        const entry = entries.find((entry) => entry.id === choice.id)
        if (entry) void resume(entry)
      }
    }}
  />
}
