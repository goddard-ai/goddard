import { css } from '../styled-system/css/index.mjs'

export default {
  body: css({
    maxHeight: '400px',
    overflow: 'auto',
    borderTop: '1px solid var(--hairline)',
    fontFamily: 'var(--code-font-family, monospace)',
    fontSize: 'calc(var(--code-font-size, 13px) * 0.923076923)',
  }),
  file: css({
    height: '24px',
    padding: '0 10px',
    display: 'flex',
    alignItems: 'center',
    color: 'var(--text-secondary)',
    borderBottom: '1px solid var(--hairline)',
    gap: '6px',
  }),
  filePath: css({
    minWidth: 0,
    flex: 1,
    overflow: 'hidden',
    textOverflow: 'ellipsis',
    whiteSpace: 'nowrap',
  }),
  additions: css({ color: 'var(--diff-add)' }),
  deletions: css({ color: 'var(--diff-remove)' }),
  note: css({ padding: '4px 12px', color: 'var(--text-tertiary)' }),
}
