import type { WakuClient } from '@waku/client'
import { AttachmentPreview } from './attachment-preview'
import { ImagePreviewTrigger } from './image-viewer'
import styles from './activity-image.style'

export function ActivityImage({ client, source }: { client: WakuClient | null; source: string }) {
  if (source.startsWith('waku-blob:')) {
    const name = source.slice('waku-blob:'.length)
    return (
      <AttachmentPreview
        client={client}
        transcript
        attachment={{
          path: '',
          mention: '',
          name,
          is_dir: false,
          is_image: true,
          blob_reference: source,
        }}
      />
    )
  }
  if (!/^(data:image\/|https?:\/\/)/i.test(source)) return <span>Image is unavailable.</span>
  return (
    <ImagePreviewTrigger source={source} name="Activity image">
      <img className={styles.image} src={source} alt="Activity image" />
    </ImagePreviewTrigger>
  )
}
