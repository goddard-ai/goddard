import { css } from '../styled-system/css/index.mjs'

export default {
  root: css({
    width: '100%',
    maxWidth: '800px',
    marginInline: 'auto',
    padding: '0 20px 8px',
  }),
  item: css({
    display: 'flex',
    gap: '8px',
    alignItems: 'center',
    padding: '8px 12px',
    border: '1px solid var(--hairline)',
    borderRadius: '10px',
    background: 'var(--raised)',
  }),
  content: css({ flex: 1, whiteSpace: 'pre-wrap', overflow: 'hidden' }),
}
