import { fileTypeIcon } from './file-type-icon'
import styles from './file-type-icon-view.style'

export function FileTypeIcon({ name }: { name: string }) {
  return <img className={styles.icon} src={`/file-types/${fileTypeIcon(name)}.png`} alt="" />
}
