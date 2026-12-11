import { cva, css } from '../styled-system/css/index.mjs'

export default {
  sendButton: cva({
    base: {
      border: '1px solid var(--hairline)',
      borderRadius: '9px',
      padding: '5px 12px',
      background: 'var(--raised)',
      color: 'var(--text)',
      cursor: 'default',
      _focusVisible: { outline: '2px solid var(--accent)' },
    },
  }),
  root: css({
    width: '100%',
    maxWidth: '800px',
    marginInline: 'auto',
    padding: '0 20px 16px',
  }),
  surface: css({
    borderRadius: '18px',
    border: '1px solid var(--hairline)',
    background: 'var(--composer)',
    padding: '10px 14px',
  }),
  input: css({
    width: '100%',
    minHeight: '56px',
    background: 'transparent',
    border: '0',
    color: 'var(--text)',
    font: 'inherit',
  }),
  status: css({ color: 'var(--text-secondary)', fontSize: '12px', marginTop: '8px' }),
  error: css({ color: 'var(--text-secondary)', fontSize: '12px', marginTop: '8px' }),
  actions: css({
    display: 'flex',
    justifyContent: 'flex-end',
    gap: '8px',
    marginTop: '8px',
  }),
}
