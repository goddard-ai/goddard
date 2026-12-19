import { expect, test } from 'bun:test'
import { beginGitOperation } from './git-operation'
import { claimRemoteGitOwner, remoteGitOwnerMatches } from './remote-git-owner'

function fixture() {
  const values = new Map<string, string>()
  const storage = {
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
  const storage = { getItem: () => null, setItem: () => {} }
  expect(claimRemoteGitOwner(storage, 'checkout', 'first')).toBe('unavailable')
  expect(remoteGitOwnerMatches(storage, 'checkout', 'first')).toBeFalse()
  expect(
    claimRemoteGitOwner(
      {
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
