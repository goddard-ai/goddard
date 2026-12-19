import { css } from '../styled-system/css/index.mjs'

export default {
  panel: css({ display: 'flex', flexDirection: 'column', minHeight: 0, height: '400px' }),
  list: css({
    display: 'flex',
    flexDirection: 'column',
    flex: 1,
    minHeight: 0,
    fontFamily: 'var(--code-font-family, monospace)',
    fontSize: 'var(--code-font-size, 13px)',
  }),
  virtualList: { flex: 1, minHeight: 0 } as const,
  row: css({ display: 'flex', minWidth: 'max-content', whiteSpace: 'pre', lineHeight: '18px' }),
  gutter: css({
    width: '52px',
    flexShrink: 0,
    paddingRight: '8px',
    textAlign: 'right',
    color: 'var(--text-tertiary)',
  }),
  text: css({ paddingRight: '12px' }),
  added: css({ background: 'var(--diff-add-bg)' }),
  removed: css({ background: 'var(--diff-remove-bg)' }),
  raw: css({
    overflow: 'auto',
    whiteSpace: 'pre',
    fontFamily: 'var(--code-font-family, monospace)',
    fontSize: 'var(--code-font-size, 13px)',
  }),
}
