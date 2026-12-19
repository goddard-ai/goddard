import { readRemoteHosts, type RemoteHost } from './remote-host-records'

export type HostFields = {
  name: string
  kind: 'ssh' | 'direct'
  destination: string
  address: string
  token: string
}

export function hostFields(host?: RemoteHost): HostFields {
  const transport = host?.transport
  return {
    kind: transport?.kind ?? 'ssh',
    name: host?.name ?? '',
    destination: transport?.kind === 'ssh' ? transport.destination : '',
    address: transport?.kind === 'direct' ? transport.address : '',
    token: transport?.kind === 'direct' ? transport.token : '',
  }
}

export function editedHost(fields: HostFields, id: string = crypto.randomUUID()): RemoteHost {
  const ssh = fields.kind === 'ssh'
  const endpoint = (ssh ? fields.destination : fields.address).trim()
  const [host] = readRemoteHosts({
    remote_hosts: [
      {
        id,
        name: fields.name.trim() || endpoint,
        ssh_destination: ssh ? endpoint : null,
        address: ssh ? '' : endpoint,
        token: ssh ? '' : fields.token.trim(),
      },
    ],
  })
  if (!host)
    throw new Error(ssh ? 'Enter an SSH destination.' : 'Enter both an address and a token.')
  return host
}

export function sshAliases(config: string) {
  const aliases: string[] = []
  for (const line of config.split('\n')) {
    const [directive, ...patterns] = line.trim().split(/\s+/)
    if (directive?.toLowerCase() !== 'host') continue
    for (const pattern of patterns) {
      if (pattern.startsWith('#')) break
      if (!pattern.startsWith('!') && !/[?*]/.test(pattern)) aliases.push(pattern)
    }
  }
  return aliases
}

// Store only explicit One edits. Unchanged Rust hosts continue to follow app.json.
export type HostChanges = { saved: RemoteHost[]; removed: string[] }

export function decodeHostChanges(raw: string | null): HostChanges {
  if (raw === null) return { saved: [], removed: [] }
  const data = JSON.parse(raw)
  const saved = readRemoteHosts(data)
  if (
    data?.version !== 1 ||
    !Array.isArray(data.remote_hosts) ||
    saved.length !== data.remote_hosts.length ||
    !Array.isArray(data.removed) ||
    data.removed.some((id: unknown) => typeof id !== 'string')
  )
    throw new Error('Invalid One remote host settings.')
  return { saved, removed: data.removed }
}

export function encodeHostChanges(changes: HostChanges) {
  return JSON.stringify({
    version: 1,
    removed: changes.removed,
    remote_hosts: changes.saved.map(({ id, name, transport }) => ({
      id,
      name,
      ...(transport.kind === 'ssh'
        ? { ssh_destination: transport.destination, address: '', token: '' }
        : { address: transport.address, token: transport.token }),
    })),
  })
}

export function mergeHosts(base: readonly RemoteHost[], changes: HostChanges) {
  const hosts = new Map(base.map((host) => [host.id, host]))
  for (const id of changes.removed) hosts.delete(id)
  for (const host of changes.saved) hosts.set(host.id, host)
  return [...hosts.values()]
}

export function changeHost(
  base: readonly RemoteHost[],
  changes: HostChanges,
  id: string,
  host: RemoteHost | null,
): HostChanges {
  const saved = new Map(changes.saved.map((item) => [item.id, item]))
  const removed = new Set(changes.removed)
  if (host) {
    if (host.id !== id) throw new Error('Remote host identity changed.')
    saved.set(id, host)
    removed.delete(id)
  } else {
    saved.delete(id)
    if (base.some((item) => item.id === id)) removed.add(id)
  }
  return { saved: [...saved.values()], removed: [...removed] }
}
