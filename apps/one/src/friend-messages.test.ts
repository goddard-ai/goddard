import { expect, test } from 'bun:test'
import type { Command, ConnectionStateListener, FriendsState, ResponsePayload } from '@waku/client'
import { watchFriendMessages, type FriendMenu, type FriendPrompt } from './friend-messages'

function snapshot(nickname: string, nodeId = 'a') {
  return { friends: [{ nodeId, name: 'A', nickname, online: false }] } as FriendsState
}

function fixture() {
  let update!: (value: FriendsState) => void
  let connection!: ConnectionStateListener
  const reads: ((reply: ResponsePayload) => void)[] = []
  const sent: Command[] = []
  const notices: string[] = []
  const state = { menu: null as FriendMenu | null, prompt: null as FriendPrompt | null }
  const client = {
    connected: true,
    subscribeConnectionState(listener: ConnectionStateListener) {
      connection = listener
      listener('connected')
      return () => {}
    },
    subscribeFriends(listener: typeof update) {
      update = listener
      return () => {}
    },
    async request(command: Command): Promise<ResponsePayload> {
      if (command.type === 'getFriends') return new Promise((resolve) => reads.push(resolve))
      sent.push(command)
      throw new Error('reply lost')
    },
  }
  const stop = watchFriendMessages(
    client,
    (menu) => (state.menu = menu),
    (prompt) => (state.prompt = prompt),
    (message) => notices.push(message),
  )
  function choose() {
    state.menu!.choose(state.menu!.recipients[0]!, 'full response')
    return state.prompt!
  }
  return { state, reads, sent, notices, stop, choose, update, connection }
}

test('a newer broadcast wins over a delayed snapshot and cancel never sends', async () => {
  const f = fixture()
  f.update(snapshot('Al'))
  f.reads[0]!({ type: 'friends', state: snapshot('Stale') })
  await Bun.sleep(0)
  expect(f.state.menu!.recipients).toEqual([{ nodeId: 'a', name: 'Al' }])
  const prompt = f.choose()
  prompt.cancel()
  prompt.confirm()
  expect(f.sent).toEqual([])
  f.stop()
})

test('recipient change, removal, disconnection or provider disposal invalidates consent', () => {
  for (const reason of ['rename', 'remove', 'replace', 'disconnect', 'dispose']) {
    const f = fixture()
    f.update(snapshot('Al'))
    const prompt = f.choose()
    if (reason === 'rename') f.update(snapshot('New name'))
    if (reason === 'remove') f.update({ friends: [] } as FriendsState)
    if (reason === 'replace') f.update(snapshot('Al', 'b'))
    if (reason === 'disconnect') f.connection('disconnected')
    if (reason === 'dispose') f.stop()
    prompt.confirm()
    expect(f.sent).toEqual([])
    if (reason !== 'dispose') f.stop()
  }
})

test('send uses the confirmed node once and never replays after a lost reply', async () => {
  const f = fixture()
  f.connection('disconnected')
  f.connection('connected')
  f.reads[1]!({ type: 'friends', state: snapshot('') })
  f.reads[0]!({ type: 'friends', state: snapshot('Stale') })
  await Bun.sleep(0)
  const prompt = f.choose()
  expect(prompt.recipient.name).toBe('A')
  expect(f.sent).toEqual([])
  f.update(snapshot(''))
  prompt.confirm()
  prompt.confirm()
  await Bun.sleep(0)
  expect(f.sent).toEqual([{ type: 'sendMessageToFriend', nodeId: 'a', text: 'full response' }])
  expect(f.notices).toHaveLength(1)
  expect(f.state.prompt).toBeNull()
  f.stop()
})
