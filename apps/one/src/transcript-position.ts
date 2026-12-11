export type TranscriptPosition =
  { kind: 'tail' } | { kind: 'row'; key: string; viewOffset: number; revision?: number }

export function capturePosition(
  keys: readonly string[],
  first: number,
  frameY: number | undefined,
  scrollY: number,
  followingEnd: boolean,
  revision?: number,
): TranscriptPosition | null {
  if (followingEnd) return { kind: 'tail' }
  const key = keys[first]
  if (!key || frameY === undefined || !Number.isFinite(frameY) || !Number.isFinite(scrollY))
    return null
  return { kind: 'row', key, viewOffset: frameY - scrollY, revision }
}

export function positionIndex(
  keys: readonly string[],
  position: TranscriptPosition | undefined,
  revision?: number,
): number | undefined {
  if (!position || position.kind === 'tail') return undefined
  if (position.revision !== revision) return undefined
  const index = keys.indexOf(position.key)
  return index < 0 ? undefined : index
}
