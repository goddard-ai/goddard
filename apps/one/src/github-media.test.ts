import { expect, test } from 'bun:test'
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync, utimesSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { cleanGithubBody, githubBodyParts, githubMediaUrl } from './github-media'
import { cacheMediaScript, githubMediaCache, mediaFile } from './github-media-cache'

test('GitHub guidance disappears and details summaries become readable Markdown', () => {
  const result = cleanGithubBody(
    'real<!-- hidden --> text <b>bold</b> <details><summary>More</summary>inner&nbsp;text</details>',
  )
  expect(result).toContain('real text bold')
  expect(result).toContain('> **More**\n\ninner text')
  expect(result).not.toContain('hidden')
  expect(result).not.toContain('<')
})

test('GitHub uploads distinguish actual src attributes, video links and quoted attributes', () => {
  const source = `<img data-src="https://example.org/ignored" alt="src='https://example.org/ignored'">
<video><source src='https://example.org/movie'></video>
<source SRC="https://example.org/image">
<IMG src='https://example.org/upload?a=1&amp;b=2'>
<video src="https://example.org/film"></video>`
  const parts = githubBodyParts(source)
  expect(parts.flatMap((part) => ('url' in part ? part.url : []))).toEqual([
    'https://example.org/image',
    'https://example.org/upload?a=1&b=2',
  ])
  const text = parts.flatMap((part) => ('source' in part ? part.source : [])).join('')
  expect(text).toContain('[video](https://example.org/movie)')
  expect(text).toContain('[video](https://example.org/film)')
  expect(text).not.toContain('ignored')
})

test('nested and reference images resolve without treating sample code as an upload', () => {
  const code = '<img src="https://example.org/ignored">'
  const source =
    '> ![alt](https://example.org/one)\n\n- ![two][ref]\n\n[ref]: https://example.org/two\n\n`' +
    code +
    '`\n\n~~~html\n' +
    code +
    '\n~~~'
  const parts = githubBodyParts(source)
  expect(parts.filter((part) => 'url' in part)).toEqual([
    { url: 'https://example.org/one', alt: 'alt' },
    { url: 'https://example.org/two', alt: 'two' },
  ])
  expect(cleanGithubBody(source).split(code)).toHaveLength(3)
})

test('only bounded HTTPS URLs without credentials can trigger the loader', () => {
  for (const target of [
    'http://example.org/a',
    'data:image/png;base64,aaaa',
    'file:///tmp/p',
    'https://a:b@example.org/img',
    'https://example.org/"',
    'https://example.org/test\nurl=other',
    'https://example.org/' + 'a'.repeat(8192),
  ])
    expect(githubMediaUrl(target)).toBeUndefined()
  expect(githubBodyParts('![blocked](file:///tmp/file)')).toEqual([{ source: 'blocked' }])
})

test('duplicate viewers share a transfer, abandoned queued work is skipped and failures can retry', async () => {
  const calls: string[] = []
  const done = Promise.withResolvers<void>()
  const cache = githubMediaCache(async (url) => {
    calls.push(url)
    if (calls.length === 1) throw new Error('offline')
    return 'cache-path'
  })
  const source = 'https://example.org/image'
  const paths: (string | null)[] = []
  cache(source, (path) => paths.push(path))
  cache(source, (path) => {
    paths.push(path)
    cache(source, (fresh) => {
      paths.push(fresh)
      done.resolve()
    })
  })
  const cancel = cache('https://example.org/unused', () => {
    throw new Error('detached')
  })
  cancel()
  await done.promise
  expect(calls).toEqual([source, source])
  expect(paths).toEqual([null, null, 'cache-path'])
})

test.skipIf(process.platform !== 'darwin')(
  'macOS cache publishes only complete bounded data and prunes oldest entries',
  async () => {
    const directory = mkdtempSync(join(tmpdir(), 'one media-'))
    try {
      const url = 'https://example.invalid/test'
      const file = await mediaFile(url)
      expect(file).toMatch(/^[a-f0-9]{64}\.media$/)
      const previous = join(directory, await mediaFile(url + '/previous'))
      writeFileSync(previous, '12345678')
      utimesSync(previous, new Date(0), new Date(0))
      const script = cacheMediaScript
        .replace('/usr/bin/curl', 'stub')
        .replace('268435456', '10')
        .replaceAll('20971520', '8')
      expect(script).not.toContain('/usr/bin/curl')
      const run = (body: string) =>
        Bun.spawnSync(
          [
            '/bin/sh',
            '-c',
            'stub() { cat >/dev/null; ' + body + '; }\n' + script,
            'test',
            directory,
            file,
          ],
          { stdin: Buffer.from('url = "' + url + '"\n') },
        )
      expect(run('printf partial > "$part"; return 1').exitCode).not.toBe(0)
      expect(run('printf 123456789 > "$part"').exitCode).not.toBe(0)
      expect(readdirSync(directory)).toHaveLength(1)
      expect(run('printf done > "$part"').exitCode).toBe(0)
      expect(readdirSync(directory)).toEqual([file])
      expect(run('return 1').exitCode).toBe(0)
      expect(readFileSync(join(directory, file), 'utf8')).toBe('done')
    } finally {
      rmSync(directory, { recursive: true, force: true })
    }
  },
)

test('linked badges retain their destination while unsafe nested images degrade to text', () => {
  expect(githubBodyParts('[![Build](https://example.org/badge)](https://example.org/run)')).toEqual([
    { alt: 'Build', url: 'https://example.org/badge', link: 'https://example.org/run' },
  ])
  expect(githubBodyParts('**![unsafe](file:///private)**')).toEqual([{ source: '**unsafe**' }])
  expect(githubBodyParts('[![blocked](http://example.org/image)](https://example.org/run)')).toEqual([
    { source: '[blocked](https://example.org/run)' },
  ])
})
