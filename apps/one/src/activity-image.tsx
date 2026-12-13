import type { WakuClient } from '@waku/client'
import { useState } from 'react'
import { AttachmentPreview } from './attachment-preview'
import { ImagePreviewTrigger } from './image-viewer'
import styles from './activity-image.style'

export function ActivityImage({ client, source }: { client: WakuClient | null; source: string }) {
  const [failedSource, setFailedSource] = useState<string | null>(null)
  const [attempt, setAttempt] = useState(0)
  if (source.startsWith('waku-blob:')) {
    const name = source.slice('waku-blob:'.length)
    return (
      <AttachmentPreview
        client={client}
        transcript
        showImageErrors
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
  if (failedSource === source)
    return (
      <div role="status">
        Image is unavailable.{' '}
        <button
          type="button"
          className="retry-button"
          onClick={() => {
            setFailedSource(null)
            setAttempt((current) => current + 1)
          }}
        >
          Retry
        </button>
      </div>
    )
  return (
    <ImagePreviewTrigger source={source} name="Activity image">
      <img
        key={attempt}
        className={styles.image}
        src={source}
        alt="Activity image"
        onError={() => setFailedSource(source)}
      />
    </ImagePreviewTrigger>
  )
}
