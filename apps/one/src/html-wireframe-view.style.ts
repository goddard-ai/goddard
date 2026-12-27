import { css } from '../styled-system/css/index.mjs'

export default {
  toolbar: css({
    display: 'flex',
    flexShrink: 0,
    flexWrap: 'wrap',
    alignItems: 'center',
    gap: '6px',
    padding: '4px 8px',
    borderBottom: '1px solid var(--hairline)',
  }),
  menu: css({
    maxWidth: '35%',
    color: 'var(--text)',
    fontSize: '1rem',
    borderRadius: '8px',
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  screen: css({
    flex: 1,
    minWidth: 0,
    color: 'var(--text)',
    fontSize: '1rem',
    borderRadius: '8px',
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  error: css({ padding: '16px', color: 'var(--error, var(--diff-remove))' }),
}
