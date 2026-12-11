import { css } from '../styled-system/css/index.mjs'

export default {
  root: css({
    display: 'flex',
    alignItems: 'center',
    flexWrap: 'wrap',
    gap: '8px',
    width: '100%',
    maxWidth: '800px',
    marginInline: 'auto',
    padding: '0 20px 8px',
    color: 'var(--text-secondary)',
  }),
  error: css({ color: 'var(--text-secondary)', fontSize: '12px' }),
}
