import { css } from '../styled-system/css/index.mjs'

export default {
  panel: css({
    flex: 1,
    minHeight: 0,
    display: 'flex',
    flexDirection: 'column',
    minWidth: 0,
  }),
  empty: css({
    display: 'flex',
    flex: 1,
    flexDirection: 'column',
    justifyContent: 'center',
    alignItems: 'center',
    gap: '6px',
    color: 'var(--text-secondary)',
  }),
  notice: css({ color: 'var(--text-secondary)' }),
}
