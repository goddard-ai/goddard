import type { WakuClient } from '@waku/client'
import { captureCommitBaseline, type CommitBaseline } from './git-commit-baseline'

// A workspace notification can arrive between the panel response and the
// legacy daemon's separate history/index reads. Retire both phases together.
export function createGitPanelReader() {
  let generation = 0
  return {
    invalidate() {
      generation++
    },
    async read(
      client: WakuClient,
      cwd: string,
      base: string | null,
      requireHistory: boolean,
    ): Promise<CommitBaseline | null | undefined> {
      const request = ++generation
      try {
        const response = await client.request({
          type: 'workspace',
          operation: { type: 'inspectGitPanel', cwd, base },
        })
        if (request !== generation) return
        if (response.type !== 'workspace' || response.result.type !== 'gitPanel')
          throw new Error('Could not load Git status.')
        const snapshot = response.result.snapshot
        if (!snapshot) return null
        const baseline = await captureCommitBaseline(client, cwd, snapshot, requireHistory)
        if (request === generation) return baseline
      } catch (cause) {
        if (request === generation) throw cause
      }
    },
  }
}
