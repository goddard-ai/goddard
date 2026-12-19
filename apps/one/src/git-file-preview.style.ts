import { css } from '../styled-system/css/index.mjs'

export default {
  panel: css({ display: 'flex', flexDirection: 'column', minWidth: 0, height: '100%', gap: '8px' }),
  header: css({
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'space-between',
    gap: '8px',
  }),
  title: css({ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }),
  content: css({
    flex: 1,
    overflow: 'auto',
    whiteSpace: 'pre',
    fontFamily: 'var(--code-font-family, monospace)',
    fontSize: 'var(--code-font-size, 13px)',
  }),
  input: css({
    flex: 1,
    minHeight: 0,
    minWidth: 0,
    fontFamily: 'var(--code-font-family, monospace)',
    fontSize: 'var(--code-font-size, 13px)',
    whiteSpace: 'pre',
  }),
}
