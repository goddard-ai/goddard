import { css } from '../styled-system/css/index.mjs'

export default {
  card: css({
    border: '1px solid var(--hairline)',
    borderRadius: '13px',
    color: 'var(--text-secondary)',
    overflow: 'hidden',
  }),
  header: css({
    display: 'flex',
    width: '100%',
    alignItems: 'center',
    gap: '6px',
    height: '34px',
    padding: '0 12px',
    background: 'transparent',
    border: 0,
    color: 'inherit',
    textAlign: 'left',
    fontWeight: '500',
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  body: css({ padding: '4px 12px 10px', borderTop: '1px solid var(--hairline)' }),
  commit: css({ display: 'flex', gap: '8px', padding: '3px 0' }),
  hash: css({ fontFamily: 'var(--code-font-family, monospace)', color: 'var(--text-tertiary)' }),
}
