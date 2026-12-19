export type RemoteHost = {
  id: string
  name: string
  transport:
    { kind: 'direct'; address: string; token: string } | { kind: 'ssh'; destination: string }
}

const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i

/** Decode the existing desktop settings without writing or exposing bearer tokens. */
export function readRemoteHosts(settings: unknown): RemoteHost[] {
  if (!settings || typeof settings !== 'object' || Array.isArray(settings)) return []
  const hosts = (settings as { remote_hosts?: unknown }).remote_hosts
  if (!Array.isArray(hosts)) return []
  const seen = new Set<string>()
  const result: RemoteHost[] = []
  for (const item of hosts) {
    if (!item || typeof item !== 'object' || Array.isArray(item)) continue
    const host = item as Record<string, unknown>
    if (typeof host.id !== 'string' || !uuid.test(host.id) || seen.has(host.id.toLowerCase()))
      continue
    if (typeof host.name !== 'string' || !host.name.trim()) continue
    const id = host.id.toLowerCase()
    if (host.ssh_destination != null) {
      if (typeof host.ssh_destination !== 'string') continue
      const destination = host.ssh_destination.trim()
      if (
        !destination ||
        destination.startsWith('-') ||
        /\s|[\u0000-\u001f\u007f]/u.test(destination)
      )
        continue
      result.push({ id, name: host.name, transport: { kind: 'ssh', destination } })
    } else {
      if (
        typeof host.address !== 'string' ||
        !host.address.trim() ||
        typeof host.token !== 'string' ||
        !host.token
      )
        continue
      result.push({
        id,
        name: host.name,
        transport: { kind: 'direct', address: host.address.trim(), token: host.token },
      })
    }
    seen.add(id)
  }
  return result
}
