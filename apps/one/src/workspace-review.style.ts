import { css } from '../styled-system/css/index.mjs'

export default {
  panel: css({
    flex: 1,
    minHeight: 0,
    display: 'flex',
    flexDirection: 'column',
    gap: '8px',
    minWidth: 0,
  }),
  toolbar: css({ display: 'flex', alignItems: 'center', gap: '8px' }),
  notice: css({ color: 'var(--text-secondary)' }),
}
