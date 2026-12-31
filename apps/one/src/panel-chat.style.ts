import { css } from '../styled-system/css/index.mjs'
export default {
  body: css({
    display: 'flex',
    flexDirection: 'column',
    flex: 1,
    minHeight: 0,
    minWidth: 0,
    overflow: 'hidden',
  }),
  empty: css({ flex: 1 }),
  notice: css({ color: 'var(--text-secondary)', fontSize: '12px', padding: '4px 8px' }),
}
