import { css } from '../styled-system/css/index.mjs'

export default {
  body: css({
    maxHeight: '400px',
    overflow: 'auto',
    borderTop: '1px solid var(--hairline)',
    fontFamily: 'monospace',
    fontSize: '12px',
  }),
  file: css({
    height: '24px',
    padding: '0 10px',
    display: 'flex',
    alignItems: 'center',
    color: 'var(--text-secondary)',
    borderBottom: '1px solid var(--hairline)',
  }),
  row: css({ display: 'flex', minWidth: 'max-content', whiteSpace: 'pre', lineHeight: '18px' }),
  gutter: css({
    width: '52px',
    flexShrink: 0,
    paddingRight: '8px',
    textAlign: 'right',
    color: 'var(--text-tertiary)',
    userSelect: 'none',
  }),
  text: css({ paddingRight: '12px' }),
  added: css({ background: 'rgba(50, 150, 90, 0.12)' }),
  removed: css({ background: 'rgba(200, 65, 65, 0.12)' }),
  note: css({ padding: '4px 12px', color: 'var(--text-tertiary)' }),
}
