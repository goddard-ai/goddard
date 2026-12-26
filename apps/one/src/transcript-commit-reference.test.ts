import { expect, test } from 'bun:test'
import { transcriptCommitCandidates, transcriptCommitLinks } from './transcript-commit-reference'
import { transcriptCodeBlocks } from './transcript-code-blocks'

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

test('commit links can decorate fragments at their original positions around a fence', () => {
  const source = 'First abc1234\n\n```sh\necho def5678\n```\n\nThen def5678'
  const candidates = transcriptCommitCandidates(source)
  const [before, code, after] = transcriptCodeBlocks(source)
  const known = new Map([['abc1234', true], ['def5678', true]])
  expect(transcriptCommitLinks(before!.source, candidates, known, before!.offset))
    .toBe('First [abc1234](goddard-commit:abc1234)\n\n')
  expect(transcriptCommitLinks(code!.source, candidates, known, code!.offset)).toBe(code!.source)
  expect(transcriptCommitLinks(after!.source, candidates, known, after!.offset))
    .toBe('\n\nThen [def5678](goddard-commit:def5678)')
})
