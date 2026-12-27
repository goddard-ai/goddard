import { expect, test } from 'bun:test'
import type { Command, ConnectionStateListener, PairingState, ResponsePayload } from '@waku/client'
import { pairingRows, watchPairing, type PairingView } from './device-pairing'

function snapshot(): PairingState {
  return {
    pending: [{ requestId: 'r', deviceName: 'Desk', transport: 'link', atMs: 1 }],
    clients: [{ clientId: 'c', name: 'Tablet', addedAtMs: 2 }],
  }
}
function fixture() {
  let view: PairingView | null = null
  let connection!: ConnectionStateListener
  let update!: (value: PairingState) => void
  const commands: Command[] = []
  const replies: ((value: ResponsePayload) => void)[] = []
  let stopped = 0
  const stop = watchPairing(
    {
      connected: true,
      subscribeConnectionState(fn) {
        connection = fn
        fn('connected')
        return () => {
          stopped++
        }
      },
      subscribePairing(fn) {
        update = fn
        return () => {
          stopped++
        }
      },
      request(command) {
        commands.push(command)
        return new Promise<ResponsePayload>((resolve) => replies.push(resolve))
      },
    },
    (next) => (view = next),
  )
  return { commands, update, connection, replies, stop, stopped: () => stopped, view: () => view! }
}

test('pairing search matches headings and device names and hides empty cards at rest', () => {
  expect(pairingRows('').requestsVisible).toBe(false)
  expect(pairingRows('').devicesVisible).toBe(false)
  expect(pairingRows('pair requests').requestsVisible).toBe(true)
  expect(pairingRows('paired devices').devicesVisible).toBe(true)
  expect(pairingRows('desk', snapshot()).pending).toHaveLength(1)
  expect(pairingRows('friends tablet', snapshot()).clients).toHaveLength(1)
})

test('an expired request stays gone after a delayed initial read', async () => {
  const f = fixture()
  f.update(snapshot())
  const old = f.view()
  f.update({ pending: [], clients: [] })
  f.replies[0]!({ type: 'pairing', state: snapshot() })
  await Promise.resolve()
  old.respond(old.state.pending[0]!, true)
  expect(f.view().state.pending).toHaveLength(0)
  expect(f.commands).toEqual([{ type: 'getPairing' }])
  f.stop()
  expect(f.stopped()).toBe(2)
})

test('approval and decline bind the request ID and suppress repeated submission', async () => {
  for (const accept of [true, false]) {
    const f = fixture()
    f.update(snapshot())
    const view = f.view()
    view.respond(view.state.pending[0]!, accept)
    view.respond(view.state.pending[0]!, !accept)
    expect(f.commands.slice(1)).toEqual([{ type: 'respondPairRequest', requestId: 'r', accept }])
    f.update({ pending: [], clients: [] })
    f.replies[1]!({ type: 'ack' })
    await Promise.resolve()
    expect(f.view().busy).toBe(false)
    expect(f.view().state.pending).toEqual([])
    expect(f.commands).toHaveLength(2)
    f.stop()
  }
})

test('reconnect invalidates stale device actions and revocation refreshes once without replay', async () => {
  const f = fixture()
  f.update(snapshot())
  const old = f.view()
  f.connection('disconnected')
  f.connection('connected')
  f.update(snapshot())
  old.revoke(old.state.clients[0]!)
  const fresh = f.view()
  expect(fresh.visit).not.toBe(old.visit)
  fresh.revoke(fresh.state.clients[0]!)
  f.replies[2]!({ type: 'ack' })
  await Promise.resolve()
  expect(f.commands.slice(2)).toEqual([
    { type: 'revokePairedClient', clientId: 'c' },
    { type: 'getPairing' },
  ])
  f.replies[3]!({ type: 'pairing', state: { clients: [], pending: [] } })
  await Promise.resolve()
  expect(f.view().state.clients).toEqual([])
  f.stop()
  fresh.revoke(fresh.state.clients[0]!)
  expect(f.commands).toHaveLength(4)
})

test('an unknown pairing outcome requires a fresh document before another action', async () => {
  const f = fixture()
  f.update(snapshot())
  const view = f.view()
  view.respond(view.state.pending[0]!, true)
  f.replies[1]!({ type: 'pairing', state: snapshot() })
  await Promise.resolve()
  expect(f.view().error).toBe(true)
  f.view().respond(view.state.pending[0]!, true)
  expect(f.commands).toHaveLength(2)
  f.update({ pending: [], clients: [] })
  expect(f.view().error).toBe(false)
  f.stop()
})
