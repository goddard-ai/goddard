import { expect, test } from 'bun:test'
import { beginGitOperation } from './git-operation'
import {
  claimRemoteGitOwner,
  remoteGitOwnerMatches,
  remoteGitPushAllowed,
} from './remote-git-owner'

function fixture() {
  const values = new Map<string, string>()
  const storage = {
    get length() {
      return values.size
    },
    key: (index: number) => [...values.keys()][index] ?? null,
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => values.set(key, value),
  }
  return { values, storage, checkout: JSON.stringify(['remote', '/repo']) }
}

test('pending recovery stays with its recorded remote after a host is repointed', () => {
  const { storage, values, checkout } = fixture()
  expect(claimRemoteGitOwner(storage, checkout, 'first')).toBe('ready')
  const key = 'goddard.one.pending-commit:' + checkout
  values.set(key, 'unconfirmed commit')
  expect(claimRemoteGitOwner(storage, checkout, 'second')).toBe('other')
  expect(claimRemoteGitOwner(storage, checkout, 'second', true)).toBe('other')
  expect(values.get(key)).toBe('unconfirmed commit')
  expect(remoteGitOwnerMatches(storage, checkout, 'first')).toBeTrue()
  expect(claimRemoteGitOwner(storage, checkout, 'first')).toBe('ready')
  values.delete(key)
  expect(claimRemoteGitOwner(storage, checkout, 'second')).toBe('switchable')
  expect(claimRemoteGitOwner(storage, checkout, 'second', true)).toBe('ready')
  expect(remoteGitOwnerMatches(storage, checkout, 'first')).toBeFalse()
})

test('legacy records require an explicit association and are never rewritten', () => {
  for (const name of ['pending-commit', 'pending-sync', 'legacy-landing']) {
    const { storage, values, checkout } = fixture()
    const key = `goddard.one.${name}:${checkout}`
    values.set(key, 'legacy recovery')
    expect(claimRemoteGitOwner(storage, checkout, 'first')).toBe('legacy')
    expect(remoteGitOwnerMatches(storage, checkout, 'first')).toBeFalse()
    expect(claimRemoteGitOwner(storage, checkout, 'first', true)).toBe('ready')
    expect(values.get(key)).toBe('legacy recovery')
  }
})

test('ownership cannot be changed while an in-process Git operation is active', () => {
  const { storage, checkout } = fixture()
  const finish = beginGitOperation(checkout)!
  expect(claimRemoteGitOwner(storage, checkout, 'first')).toBe('busy')
  finish()
  expect(claimRemoteGitOwner(storage, checkout, 'first')).toBe('ready')
})

test('unavailable or non-persistent storage fences remote Git recovery', () => {
  const storage = { length: 0, key: () => null, getItem: () => null, setItem: () => {} }
  expect(claimRemoteGitOwner(storage, JSON.stringify(['remote', '/repo']), 'first')).toBe(
    'unavailable',
  )
  expect(remoteGitOwnerMatches(storage, 'checkout', 'first')).toBeFalse()
  expect(
    claimRemoteGitOwner(
      {
        length: 0,
        key: () => null,
        getItem: () => {
          throw new Error()
        },
        setItem: () => {},
      },
      'checkout',
      'first',
    ),
  ).toBe('unavailable')
})

test('landing receipts for any task fence ownership while unrelated receipts do not', () => {
  const { storage, values, checkout } = fixture()
  const key = 'goddard.one.landing-receipt.v1:' + JSON.stringify(['remote', 'task', '/repo'])
  const unrelated =
    'goddard.one.landing-receipt.v1:' + JSON.stringify(['remote', 'task', '/elsewhere'])
  values.set(unrelated, '{"job":1}')
  values.set(key, '{"job":1}')
  expect(claimRemoteGitOwner(storage, checkout, 'first')).toBe('legacy')
  expect(claimRemoteGitOwner(storage, checkout, 'first', true)).toBe('ready')
  expect(claimRemoteGitOwner(storage, checkout, 'second', true)).toBe('other')
  expect(values.get(key)).toBe('{"job":1}')
  values.delete(key)
  expect(claimRemoteGitOwner(storage, checkout, 'second')).toBe('switchable')
})

test('malformed receipt scopes fence a new ownership claim', () => {
  const { storage, values, checkout } = fixture()
  values.set('goddard.one.landing-receipt.v1:broken', '{}')
  expect(claimRemoteGitOwner(storage, checkout, 'first')).toBe('unavailable')
})

test('an older owner binding does not silently adopt an existing landing receipt', () => {
  const { storage, values, checkout } = fixture()
  const owner = 'goddard.one.remote-git-owner.v1:' + checkout
  const key = 'goddard.one.landing-receipt.v1:' + JSON.stringify(['remote', 'task', '/repo'])
  values.set(owner, 'first')
  values.set(key, '{"job":1}')
  expect(remoteGitOwnerMatches(storage, checkout, 'first')).toBeFalse()
  expect(claimRemoteGitOwner(storage, checkout, 'first')).toBe('legacy')
  expect(claimRemoteGitOwner(storage, checkout, 'second', true)).toBe('other')
  expect(claimRemoteGitOwner(storage, checkout, 'first', true)).toBe('ready')
  expect(values.get(key)).toBe('{"job":1}')
  expect(remoteGitOwnerMatches(storage, checkout, 'first')).toBeTrue()
})

test('a clean older binding upgrades without a prompt, but a different receipt owner is fenced', () => {
  const { storage, values, checkout } = fixture()
  const owner = 'goddard.one.remote-git-owner.v1:' + checkout
  const receiptOwner = 'goddard.one.remote-git-receipt-owner.v1:' + checkout
  const key = 'goddard.one.landing-receipt.v1:' + JSON.stringify(['remote', 'task', '/repo'])
  values.set(owner, 'first')
  expect(claimRemoteGitOwner(storage, checkout, 'first')).toBe('ready')
  values.set(receiptOwner, 'second')
  values.set(key, '{"job":1}')
  expect(claimRemoteGitOwner(storage, checkout, 'first', true)).toBe('other')
  values.delete(owner)
  expect(claimRemoteGitOwner(storage, checkout, 'first', true)).toBe('other')
})

test('remote landed pushes require the bound owner and no unresolved checkout operation', () => {
  const { storage, values, checkout } = fixture()
  expect(remoteGitPushAllowed(storage, checkout, 'first')).toBeFalse()
  expect(claimRemoteGitOwner(storage, checkout, 'first')).toBe('ready')
  expect(remoteGitPushAllowed(storage, checkout, 'first')).toBeTrue()
  expect(remoteGitPushAllowed(storage, checkout, 'second')).toBeFalse()
  for (const name of ['pending-commit', 'pending-sync', 'legacy-landing']) {
    const key = `goddard.one.${name}:${checkout}`
    values.set(key, 'pending')
    expect(remoteGitPushAllowed(storage, checkout, 'first')).toBeFalse()
    values.delete(key)
  }
})
