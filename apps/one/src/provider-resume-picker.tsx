import type { AgentSession, Project, ProviderKind, ProviderSessionSummary, WakuClient } from '@waku/client'
import { useEffect, useRef, useState } from 'react'
import { FinderProjectSwitcher } from './finder-project-switcher'
import { importProviderSession, providerSessionKey } from './provider-session-import'
import { providers } from './sidebar-model-detail'

export function ProviderResumePicker({ client, initial, selected, tasks, current, close, open }: {
  client: WakuClient
  initial: ProviderKind
  selected?: AgentSession
  tasks: readonly AgentSession[]
  current(): boolean
  close(): void
  open(task: AgentSession, project?: Project): void
}) {
  const [provider, setProvider] = useState<ProviderKind>(initial === 'antigravity' ? 'codex' : initial)
  const [chooseProvider, setChooseProvider] = useState(false)
  const [disabled, setDisabled] = useState<ProviderKind[]>([])
  const [summaries, setSummaries] = useState<ProviderSessionSummary[]>([])
  const [loading, setLoading] = useState(true)
  const [importing, setImporting] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const latest = useRef({ current, selected, open })
  latest.current = { current, selected, open }
  const mounted = useRef(false)
  const importingRef = useRef(false)

  useEffect(() => {
    mounted.current = true
    void client.request({ type: 'getSettings' }).then((reply) => {
      if (!mounted.current || !latest.current.current() || reply.type !== 'settings') return
      const disabled = reply.settings.disabled_providers ?? []
      setDisabled(disabled)
      if (disabled.includes(provider)) {
        setLoading(false)
        setError(null)
        setChooseProvider(true)
      }
    }).catch(() => {})
    return () => { mounted.current = false }
  }, [client])

  useEffect(() => {
    if (chooseProvider) return
    let active = true
    setLoading(true)
    setSummaries([])
    setError(null)
    void client.request({ type: 'listProviderSessions', provider, limit: 250 }).then((reply) => {
      if (!active || !latest.current.current()) return
      if (reply.type !== 'providerSessions') throw new Error('Could not list provider conversations.')
      setSummaries(reply.sessions)
      if (reply.status === 'unsupported' || reply.status === 'binaryMissing')
        setError(reply.status === 'unsupported' ? 'This provider cannot list saved conversations.' : 'The provider CLI was not found.')
    }).catch((cause) => {
      if (active) setError(cause instanceof Error ? cause.message : 'Could not list provider conversations.')
    }).finally(() => {
      if (active) setLoading(false)
    })
    return () => { active = false }
  }, [client, provider, chooseProvider])

  async function resume(summary: ProviderSessionSummary) {
    if (importingRef.current) return
    importingRef.current = true
    setImporting(true)
    setError(null)
    const current = () => mounted.current && latest.current.current()
    try {
      const result = await importProviderSession(client, summary, current, latest.current.selected)
      if (current()) latest.current.open(result.task, result.project)
    } catch (cause) {
      if (current()) setError(cause instanceof Error ? cause.message : 'Could not resume the conversation.')
    } finally {
      importingRef.current = false
      if (mounted.current) setImporting(false)
    }
  }

  const imported = new Set(tasks.flatMap((task) => task.provider_cursor ? [providerSessionKey(task.provider_cursor)] : []))
  const entries = summaries.filter((summary) => !imported.has(providerSessionKey(summary.cursor)))
  const owner = { kind: 'local' } as const
  return <FinderProjectSwitcher
    key={chooseProvider ? 'provider' : provider}
    title={chooseProvider ? 'Choose a provider' : `Resume ${providers[provider].name} conversation`}
    projects={chooseProvider
      ? (Object.keys(providers) as ProviderKind[]).filter((id) => id !== 'antigravity' && !disabled.includes(id))
        .map((id) => ({ id, name: providers[id].name, path: '', owner, recent: 0 }))
      : entries.map((summary) => ({
        id: providerSessionKey(summary.cursor),
        name: summary.title || 'Untitled conversation',
        path: summary.cwd + (summary.cwd_missing ? ' · Folder missing' : ''),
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
        const summary = entries.find((entry) => providerSessionKey(entry.cursor) === choice.id)
        if (summary) void resume(summary)
      }
    }}
  />
}
