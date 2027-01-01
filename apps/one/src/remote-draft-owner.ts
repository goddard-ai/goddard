import type { RemoteHost } from './remote-host-records'

// Reuse terminal recovery's transport identity. A rename keeps the same
// endpoint, but repointing a host must never inherit message contents.
export async function remoteTransportScope({ id, transport }: RemoteHost) {
  const fields =
    transport.kind === 'direct'
      ? [transport.kind, transport.address, transport.token]
      : [transport.kind, transport.destination]
  const bytes = new TextEncoder().encode(JSON.stringify(['remote-terminal-v1', id, ...fields]))
  const digest = await crypto.subtle.digest('SHA-256', bytes)
  return (
    'remote-terminal-v1:' +
    Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, '0')).join('')
  )
}

export async function remoteMessageOwner(root: string, host: RemoteHost) {
  return JSON.stringify(['remote-drafts', root, await remoteTransportScope(host)])
}

export function remoteDraftOwner(identity: object) {
  if ('draftOwner' in identity && typeof identity.draftOwner === 'string' && identity.draftOwner)
    return identity.draftOwner
  throw new Error('The remote draft owner is unavailable.')
}
