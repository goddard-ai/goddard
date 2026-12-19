import { expect, test } from 'bun:test'
import { commitAuthorAvatar } from './commit-author-avatar'

test('commit card uses the desktop avatar sources and normalizes addresses', () => {
  expect(commitAuthorAvatar(' 123+Alice@users.noreply.github.com ')).toBe(
    'https://github.com/alice.png?size=64',
  )
  expect(commitAuthorAvatar('ALICE@users.noreply.github.com')).toBe(
    'https://github.com/alice.png?size=64',
  )
  expect(commitAuthorAvatar(' Test ')).toBe(
    'https://www.gravatar.com/avatar/098f6bcd4621d373cade4e832627b4f6?s=64&d=identicon',
  )
  expect(commitAuthorAvatar(' ')).toBeNull()
})
