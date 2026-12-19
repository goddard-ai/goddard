import type { WakuClient } from '@waku/client'

/** Read from the listed workspace rather than from the selected editor draft. */
export async function readWorkspaceFileForCopy(
  client: WakuClient,
  root: string,
  relativePath: string,
): Promise<string> {
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'readTextFile', root, relative_path: relativePath },
  })
  if (response.type !== 'workspace' || response.result.type !== 'textFile')
    throw new Error('Could not copy file contents.')
  return response.result.content
}
