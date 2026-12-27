import { expect, test } from 'bun:test'
import { localServerURL, openServerKey, queueServer, ServerDetector } from './terminal-localhost'

test('terminal links normalize bind addresses and keep balanced paths', () => {
  const detector = new ServerDetector()
  expect(detector.scan('Listening on 0.0.0.0:3000')).toBe('http://localhost:3000/')
  expect(detector.scan('Local: http://localhost:3000/')).toBeUndefined()
  expect(detector.scan('(http://127.0.0.1:4000/api(a)).')).toBe('http://127.0.0.1:4000/api(a)')
  expect(detector.scan('[::1]:8080')).toBe('http://[::1]:8080/')
  expect(detector.scan('https://DEV.localhost:9000/path?q=test')).toBe(
    'https://dev.localhost:9000/path?q=test',
  )
})

test('ordinary external URLs, credentials and malformed ports never become Open actions', () => {
  for (const text of [
    'localhost',
    'localhost:',
    'http://localhost.example.com',
    'my-localhost:123',
    'https://localhost@evil.com',
    'http://evil.com/localhost:3000',
    'localhost:65536',
    'localhost:300000',
    'ftp://localhost:8000',
  ]) {
    expect(new ServerDetector().scan(text)).toBeUndefined()
  }
  for (const value of [
    'file:///etc/hosts',
    'https://user@localhost:3000',
    'http://localhost.evil.com',
    'javascript:alert(1)',
    'http://localhost:3000\\@evil.com',
  ]) {
    expect(localServerURL(value)).toBeUndefined()
  }
})

test('restored history stays silent and named TLS addresses win a batch', () => {
  const detector = new ServerDetector()
  expect(detector.scan('localhost:3000', true)).toBeUndefined()
  expect(detector.scan('localhost:3000')).toBeUndefined()
  const output = 'https://project.localhost\nlocalhost:5001'
  expect(detector.scan(output)).toBe('https://project.localhost/')
  expect(detector.scan(output)).toBeUndefined()
})

test('server notices coalesce per terminal while preserving queue order', () => {
  const first = { id: 'a', url: 'http://localhost:3000/' }
  const second = { id: 'b', url: 'http://localhost:3001/' }
  const named = { id: 'a', url: 'https://project.localhost/' }
  const queue = queueServer(queueServer([first], second), named)
  expect(queue).toEqual([named, second])
  expect(queueServer(queue, first)).toBe(queue)
  expect(queueServer(queue, named)).toBe(queue)
})

test('Cmd-Option-O uses the physical key and allows Shift and excludes composition', () => {
  const event = { metaKey: true, altKey: true, code: 'KeyO', key: 'ø' } as KeyboardEvent
  expect(openServerKey(event)).toBe(true)
  expect(openServerKey({ ...event, shiftKey: true } as KeyboardEvent)).toBe(true)
  expect(openServerKey({ ...event, isComposing: true } as KeyboardEvent)).toBe(false)
})
