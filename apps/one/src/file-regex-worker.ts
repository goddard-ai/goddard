import {
  findFileRegex,
  replaceFileRegex,
  type RegexRequest,
  type RegexReplaceRequest,
} from './file-regex-search'

export async function findFileRegexInBackground(input: RegexRequest) {
  'use background'
  return findFileRegex(input)
}

export async function replaceFileRegexInBackground(input: RegexReplaceRequest) {
  'use background'
  return replaceFileRegex(input)
}
