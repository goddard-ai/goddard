import { css } from '../styled-system/css/index.mjs'

export default {
  popup: css({
    width: '480px',
    maxWidth: 'calc(100% - 32px)',
    padding: '16px',
    display: 'flex',
    flexDirection: 'column',
    gap: '12px',
    borderRadius: '12px',
    background: 'var(--raised)',
    color: 'var(--text)',
    border: '1px solid var(--line)',
  }),
  actions: css({ display: 'flex', justifyContent: 'flex-end', gap: '8px' }),
}
