import type { SavedTranscript } from './transcript-data'

export function transcriptLanding(savedTranscript: SavedTranscript | null, messageId?: string) {
  const landingEntry =
    messageId && savedTranscript?.kind === 'window'
      ? savedTranscript.window.entries.find((entry) =>
          entry.data.kind === 'message'
            ? entry.data.message.id === messageId
            : entry.data.activity.id === messageId,
        )
      : undefined
  const legacyLandingBlock =
    messageId && savedTranscript?.kind === 'legacy'
      ? savedTranscript.session.transcript_blocks.findIndex(
          (block) =>
            block.content.kind === 'activities' &&
            block.content.data.some((activity) => activity.id === messageId),
        )
      : -1
  const landingActivityId =
    landingEntry?.data.kind === 'activity'
      ? landingEntry.data.activity.id
      : legacyLandingBlock >= 0
        ? messageId
        : undefined
  const landingRowKey = messageId
    ? landingActivityId
      ? legacyLandingBlock >= 0
        ? `block-${legacyLandingBlock}`
        : landingEntry?.blockIndex == null
          ? `activity-${landingActivityId}`
          : `block-${landingEntry.blockIndex}`
      : `message-${messageId}`
    : undefined

  return { landingActivityId, landingRowKey }
}
