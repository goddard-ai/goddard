import { css } from '../styled-system/css/index.mjs'
import dialog from './git-commit-dialog.style'

export default {
  ...dialog,
  status: css({
    flexShrink: 0,
    padding: '2px 7px',
    borderRadius: '11px',
    fontSize: '12px',
    background: 'var(--selected)',
    color: 'var(--warning)',
    '&[data-status=active]': { color: 'var(--accent)' },
    '&[data-status=paused]': { color: 'var(--text-secondary)' },
    '&[data-status=complete]': { color: 'var(--diff-add)' },
  }),
  usage: css({ marginLeft: 'auto', fontSize: '12px', color: 'var(--text-tertiary)' }),
  notice: css({ padding: '0 20px 10px', color: 'var(--text-secondary)', fontSize: '12.5px' }),
}
