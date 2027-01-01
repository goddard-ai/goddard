import { rejects } from 'node:assert/strict'
import type { WakuClient } from '@waku/client'
import { existsSync } from 'node:fs'
import { writeFile } from 'node:fs/promises'
import { join } from 'node:path'
import { TerminalSession } from '../src/terminal-session'

// Exercise a real PTY and its destructive output-tail drain. Lose the claim
// acknowledgement both before and after the session sees the saved bytes.
export async function checkInterruptedTerminalReplay(client: WakuClient, directory: string) {
  const id = crypto.randomUUID()
  let claims = 0
  let loseRestoreReply = false
  let held: (() => void)[] | undefined
  const timeout = 'Simulated reconnect timeout before terminal output.'
  let recovered = ''
  let screen = ''
  let failure: string | undefined
  let resets = 0
  const decoder = new TextDecoder()
  const transport = {
    get connected() {
      return client.connected
    },
    subscribe(session: string, runtime: string, listener: Parameters<WakuClient['subscribe']>[2]) {
      return client.subscribe(session, runtime, event => {
        if (held) held.push(() => listener(event))
        else listener(event)
      })
    },
    subscribeConnectionState: client.subscribeConnectionState.bind(client),
    notify: client.notify.bind(client),
    async request(...args: Parameters<WakuClient['request']>) {
      const response = await client.request(...args)
      if (args[0].type !== 'resizeTerminal') return response
      if (response.type !== 'ack') throw new Error('Terminal replay claim failed.')
      if (held) throw new Error(timeout)
      if (loseRestoreReply) {
        loseRestoreReply = false
        throw new Error('Simulated restore timeout.')
      }
      if (++claims === 1) {
        client.disconnect()
        throw new Error('Interrupted terminal claim.')
      }
      return response
    },
  } as WakuClient
  const session = (resume: boolean) =>
    new TerminalSession(
      transport,
      id,
      undefined,
      directory,
      {
        recovered(message) {
          recovered = message
        },
        output(bytes) {
          screen += decoder.decode(bytes, { stream: true })
        },
        async reset() {
          resets++
          screen = ''
        },
        exit() {
          failure = 'The replay shell exited early.'
        },
        error(message) {
          failure = message
        },
      },
      resume,
    )
  let terminal = session(false)
  const send = (line: string, epoch = terminal.inputEpoch) =>
    terminal.write(new TextEncoder().encode(line + '\n'), epoch)
  async function waitFor(check: () => boolean, message: string) {
    const deadline = Date.now() + 5000
    while (!failure && !check() && Date.now() < deadline) await Bun.sleep(10)
    if (failure || !check()) throw new Error(failure ?? message)
  }
  const gate = (name: string) => 'replay-' + id + '-' + name
  const release = (name: string) => writeFile(join(directory, gate(name)), '')
  const ready = (name: string) => existsSync(join(directory, gate(name)))
  try {
    await terminal.open(80, 24)
    await send(
      "stty -echo; marker=kept; printf '\\n%s%s\\n' 'before-' 'disconnect'; " +
        `while [ ! -f ${gate('one')} ]; do sleep 0.02; done; ` +
        `printf '\\nfirst-tail\\n'; touch ${gate('first')}; ` +
        `while [ ! -f ${gate('two')} ]; do sleep 0.02; done; ` +
        `printf '\\nsecond-tail\\n'; touch ${gate('second')}`,
    )
    await waitFor(() => screen.includes('before-disconnect'), 'The replay shell did not start.')
    const oldEpoch = terminal.inputEpoch
    client.disconnect()
    await release('one')
    await waitFor(() => ready('first'), 'No output during the first disconnect.')
    await client.connect()
    await waitFor(() => !client.connected && claims === 1, 'The first replay was not interrupted.')
    await release('two')
    await waitFor(() => ready('second'), 'No output during the second disconnect.')
    await client.connect()
    await send('marker=stale', oldEpoch)
    await send('printf "\\nresult-%s\\n" "$marker"')
    await waitFor(
      () => screen.includes('result-kept'),
      'The original shell did not accept fresh input.',
    )
    const lines = screen.replaceAll('\r', '').split('\n')
    const markers = lines.filter((line) =>
      ['before-disconnect', 'first-tail', 'second-tail', 'result-kept'].includes(line),
    )
    if (resets || markers.join(',') !== 'before-disconnect,first-tail,second-tail,result-kept')
      throw new Error('Interrupted replay lost, duplicated or reordered terminal output.')

    // Hold delivery past the failed request. The first real tail includes
    // text already on screen as well as output produced while disconnected.
    await send(
      `printf '\\npainted-%s\\n' "$marker"; while [ ! -f ${gate('release')} ]; do sleep 0.02; done; ` +
        `printf '\\noffline-%s\\n' "$marker"; touch ${gate('offline')}; ` +
        `while [ ! -f ${gate('live')} ]; do sleep 0.02; done; printf '\\nlive-%s\\n' "$marker"`,
    )
    await waitFor(() => screen.includes('painted-kept'), 'The shell did not print the prefix.')
    client.disconnect()
    await release('release')
    await waitFor(() => ready('offline'), 'The offline marker was not written.')
    held = []
    await client.connect()
    await rejects(terminal.pendingAttachment!, /Simulated reconnect timeout/)
    if (failure !== timeout || terminal.attached || screen.includes('offline-kept') || !held.length)
      throw new Error('The late PTY output did not stay pending through the timeout.')
    failure = undefined
    const delayed = held
    held = undefined
    for (const deliver of delayed) deliver()
    await waitFor(() => screen.includes('offline-kept'), 'The late PTY tail was lost.')
    await release('live')
    await waitFor(() => screen.includes('live-kept'), 'Live output stopped after the timeout.')
    client.disconnect()
    await client.connect()
    await send('printf "\\nreclaimed-%s\\n" "$marker"')
    await waitFor(() => screen.includes('reclaimed-kept'), 'The next claim did not restore input.')
    const seen = screen.match(/(?:painted|offline|live|reclaimed)-kept/g)
    if (String(recovered) !== timeout || resets ||
        seen?.join(',') !== 'painted-kept,offline-kept,live-kept,reclaimed-kept')
      throw new Error('A late PTY tail duplicated output, reset the screen or lost the shell.')

    // Exceed the daemon’s 256 KiB retention window while disconnected. Only
    // the retained suffix belongs on the reset screen.
    await send(
      `touch ${gate('waiting')}; while [ ! -f ${gate('overflow')} ]; do sleep 0.02; done; ` +
        `printf 'discard-this-prefix'; head -c 300000 /dev/zero | tr '\\000' x; ` +
        `printf '\\nretained-suffix\\n'; touch ${gate('done')}`,
    )
    await waitFor(() => ready('waiting'), 'The overflow shell did not reach its gate.')
    client.disconnect()
    await release('overflow')
    await waitFor(() => ready('done'), 'The shell did not finish the oversized output.')
    await client.connect()
    await send('printf "\\nafter-%s\\n" "$marker"')
    await waitFor(() => screen.includes('after-kept'), 'Input failed after the replay reset.')
    if (
      Number(resets) !== 1 ||
      screen.includes('result-kept') ||
      screen.includes('discard-this-prefix') ||
      !screen.startsWith('x'.repeat(255 * 1024)) ||
      screen.split('retained-suffix').length !== 2
    )
      throw new Error(
        `Oversized terminal replay failed (resets=${resets}, length=${screen.length}, suffixes=${screen.split('retained-suffix').length - 1}).`,
      )

    // Recreate the renderer and lose its initial restore reply. The daemon
    // has claimed the shell, so live output can still arrive after timeout.
    await send(
      `touch ${gate('restore')}; while [ ! -f ${gate('late')} ]; do sleep 0.02; done; ` +
        `printf '\\nlate-%s\\n' "$marker"`,
    )
    await waitFor(() => ready('restore'), 'The shell did not reach the restore gate.')
    terminal.detach()
    client.disconnect()
    await client.connect()
    screen = ''
    terminal = session(true)
    loseRestoreReply = true
    await rejects(terminal.open(80, 24), /Simulated restore timeout/)
    await release('late')
    await waitFor(() => screen.includes('late-kept'), 'Late output was lost after restore timeout.')
    client.disconnect()
    await client.connect()
    await send('printf "\\nrestored-%s\\n" "$marker"')
    await waitFor(
      () => screen.includes('restored-kept'),
      'Restored terminal input did not reach the shell.',
    )
    if (screen.split('late-kept').length !== 2 || recovered !== 'Simulated restore timeout.')
      throw new Error('Restored terminal duplicated output or kept the timeout error.')
  } finally {
    if (client.connected) await terminal.close()
    else terminal.detach()
  }
}
