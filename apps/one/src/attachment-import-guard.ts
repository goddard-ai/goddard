export type AttachmentImportCurrent = () => boolean

/** Stop before additional reads or uploads after the initiating visit ends. */
export function requireAttachmentImport(current: AttachmentImportCurrent = () => true) {
  if (!current()) throw new Error('The attachment import was cancelled.')
}
