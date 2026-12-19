import { expect, test } from 'bun:test'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { askpassRelay, createAskpassReader } from './ssh-askpass'

test('the relay carries repeated prompts with literal replies through private pipes', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'one-askpass-'))
  try {
    const child = Bun.spawn(
      [
        '/bin/bash',
        '-c',
        askpassRelay,
        'relay',
        dir,
        '/bin/bash',
        '-c',
        String.raw`
      test "$SSH_ASKPASS_REQUIRE" = force || exit 2
      test "$("$SSH_ASKPASS" 'first')" = '  a\b $d  ' || exit 3
      test "$("$SSH_ASKPASS" 'second')" = '' || exit 4
      exit 7
    `,
      ],
      { stdin: 'pipe', stdout: 'pipe', stderr: 'pipe' },
    )
    child.stdin.write('  a\\b $d  \n\n')
    child.stdin.end()
    expect(await child.exited).toBe(7)
    expect(await new Response(child.stdout).text()).toBe('ask first\nask second\n')
    expect(await new Response(child.stderr).text()).toBe('')
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})

test('partial prompts wait and cancellation drains subsequent requests silently', async () => {
  const prompts: string[] = []
  const replies: string[] = []
  const read = createAskpassReader(
    async (prompt) => {
      prompts.push(prompt)
      return null
    },
    new AbortController().signal,
    (line) => replies.push(line),
  )
  await read('ask pass')
  expect(prompts).toEqual([])
  await read('phrase\n')
  await read('ask again\n')
  expect(prompts).toEqual(['passphrase'])
  expect(replies).toEqual(['\n', '\n'])
})

test('aborting a connection retires its prompt and ignores delayed answers', async () => {
  const { createSshPromptStore } = await import('./ssh-prompt-store')
  const prompts = createSshPromptStore()
  const abort = new AbortController()
  const replies: string[] = []
  const read = createAskpassReader(prompts.ask, abort.signal, (line) => replies.push(line))
  const first = read('ask first\n')
  const oldId = prompts.state.current!.id
  abort.abort()
  expect(prompts.state.current).toBeNull()
  const second = prompts.ask('second', new AbortController().signal)
  prompts.answer(oldId, 'stale')
  expect(prompts.state.current?.prompt).toBe('second')
  prompts.answer(prompts.state.current!.id, 'current')
  expect(await second).toBe('current')
  await first
  expect(replies).toEqual([])
  expect(prompts.state.current).toBeNull()
})

test('a multiline answer cannot prefill a subsequent challenge', async () => {
  const replies: string[] = []
  const read = createAskpassReader(
    async () => 'one\ntwo',
    new AbortController().signal,
    (line) => replies.push(line),
  )
  await read('ask first\n')
  await read('ask second\n')
  expect(replies).toEqual(['\n', '\n'])
})
