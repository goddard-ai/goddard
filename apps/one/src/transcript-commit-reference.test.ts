import { expect, test } from 'bun:test'
import { transcriptCommitCandidates, transcriptCommitLinks } from './transcript-commit-reference'

test('only confirmed hashes become links without rewriting existing Markdown links or code blocks', () => {
  const source = 'Reviewed ABC1234 and `def5678`. Unknown deadbee. ' +
    '[abcdef0](https://example.test) abcdef1-abcd and $abcdef2$.\n\n```sh\nabcdef3\n```'
  const candidates = transcriptCommitCandidates(source)
  expect(candidates.map(({ sha }) => sha)).toEqual(['abc1234', 'def5678', 'deadbee'])
  expect(transcriptCommitLinks(source, candidates, new Map([
    ['abc1234', true], ['def5678', true],
  ]))).toBe(source
    .replace('ABC1234', '[ABC1234](goddard-commit:abc1234)')
    .replace('`def5678`', '[`def5678`](goddard-commit:def5678)'))
})
