import commandStyles from './composer-command-picker.style'
import { css } from '../styled-system/css/index.mjs'

export default {
  popup: commandStyles.popup,
  row: commandStyles.row,
  number: commandStyles.name,
  title: commandStyles.description,
  match: commandStyles.match,
  icon: css({ width: '12px', height: '12px', flexShrink: 0 }),
  open: css({ color: 'var(--diff-add)' }),
  done: css({ color: 'var(--done)' }),
  closed: css({ color: 'var(--diff-remove)' }),
  muted: css({ color: 'var(--text-tertiary)' }),
}
