import { css } from '../styled-system/css/index.mjs'

export default {
  scrim: css({
    background: 'rgba(0,0,0,.16)',
    '[data-theme=dark] &': { background: 'rgba(0,0,0,.34)' },
    '@media (prefers-color-scheme: dark)': {
      ':root:not([data-theme=light]) &': { background: 'rgba(0,0,0,.34)' },
    },
  }),
  card: css({
    width: 'min(460px, calc(100% - 48px))',
    background: 'var(--composer)',
    color: 'var(--text)',
    borderRadius: '21px',
    overflow: 'hidden',
    boxShadow: '0 20px 60px rgba(0,0,0,0.3)',
  }),
  body: css({ padding: '14px 16px 12px', display: 'flex', flexDirection: 'column', gap: '6px' }),
  title: css({ fontSize: '14px' }),
  description: css({ fontSize: '12.5px', lineHeight: '17px', color: 'var(--text-secondary)' }),
  actions: css({
    padding: '8px',
    display: 'flex',
    flexDirection: 'column',
    gap: '2px',
    borderTop: '1px solid var(--hairline)',
  }),
  action: css({
    display: 'flex',
    alignItems: 'center',
    gap: '9px',
    width: '100%',
    padding: '8px',
    border: 0,
    borderRadius: '7px',
    background: 'transparent',
    color: 'var(--text)',
    textAlign: 'left',
    _hover: { background: 'var(--selected)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
}
