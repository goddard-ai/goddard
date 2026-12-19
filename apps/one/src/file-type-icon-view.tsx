import { fileTypeIcon } from './file-type-icon'
import styles from './file-type-icon-view.style'

export function FileTypeIcon({ name, size }: { name: string; size?: number }) {
  return (
    <img
      style={size ? { width: size, height: size } : undefined}
      className={styles.icon}
      src={`/file-types/${fileTypeIcon(name)}.png`}
      alt=""
    />
  )
}
