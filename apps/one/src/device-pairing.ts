import type { PairedClientInfo, PairingState, PairRequestInfo, WakuClient } from '@waku/client'

export type PairingView = {
  visit: number
  state: PairingState
  busy: boolean
  error: boolean
  respond(request: PairRequestInfo, accept: boolean): void
  revoke(device: PairedClientInfo): void
}

export function pairingRows(query: string, state?: PairingState) {
  const terms = query.trim().toLowerCase().split(/\s+/)
  const matches = (name: string) =>
    terms.every((term) => ('friends ' + name.toLowerCase()).includes(term))
  const pending = state?.pending.filter((row) => matches(row.deviceName)) ?? []
  const clients = state?.clients.filter((row) => matches(row.name)) ?? []
  return {
    pending,
    clients,
    requestsVisible: !!pending.length || (!!query.trim() && matches('Pair requests')),
    devicesVisible: !!clients.length || (!!query.trim() && matches('Paired devices')),
  }
}

export function watchPairing(
  client: Pick<
    WakuClient,
    'subscribePairing' | 'subscribeConnectionState' | 'connected' | 'request'
  >,
  publish: (view: PairingView | null) => void,
) {
  let generation = 0
  let revision = 0
  let busy = false
  let error = false
  let current: PairingState | null = null
  function display(state: PairingState) {
    current = state
    const visit = generation
    // Bind each action to the exact row the user saw. A reconnect invalidates
    // it even when the new daemon reports an identical device name.
    async function act(target: PairRequestInfo | PairedClientInfo, accept?: boolean) {
      if (busy || error || !client.connected || visit !== generation || current !== state) return
      if ('requestId' in target ? !state.pending.includes(target) : !state.clients.includes(target))
        return
      busy = true
      error = false
      display(state)
      try {
        const result = await client.request(
          'requestId' in target
            ? { type: 'respondPairRequest', requestId: target.requestId, accept: !!accept }
            : { type: 'revokePairedClient', clientId: target.clientId },
        )
        if (result.type !== 'ack') throw new Error('Unexpected pairing reply')
        if (visit === generation && current === state) await read()
      } catch {
        if (visit === generation) error = true
      } finally {
        if (visit === generation && current) {
          busy = false
          display(current)
        }
      }
    }
    publish({
      visit,
      state,
      busy,
      error,
      respond: (row, accept) => void act(row, accept),
      revoke: (row) => void act(row),
    })
  }
  async function read() {
    const start = ++revision
    try {
      const reply = await client.request({ type: 'getPairing' })
      if (start !== revision) return
      if (reply.type !== 'pairing') throw new Error('Unexpected pairing snapshot')
      error = false
      display(reply.state)
    } catch {
      if (start !== revision) return
      error = true
      display({ pending: [], clients: [] })
    }
  }
  const stopUpdates = client.subscribePairing((state) => {
    if (!client.connected) return
    revision++
    error = false
    display(state)
  })
  const stopConnection = client.subscribeConnectionState((status) => {
    generation++
    revision++
    current = null
    busy = false
    error = false
    publish(null)
    if (status === 'connected') void read()
  })
  return () => {
    revision++
    generation++
    current = null
    stopUpdates()
    stopConnection()
  }
}
