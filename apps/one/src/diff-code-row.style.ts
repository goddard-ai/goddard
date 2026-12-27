import { css } from '../styled-system/css/index.mjs'

export default {
  row: css({
    _focusVisible: { outline: '2px solid var(--accent)', outlineOffset: '-2px' },
    display: 'flex',
    width: '100%',
    minWidth: 0,
    flexShrink: 0,
    fontFamily: 'var(--code-font-family, monospace)',
    fontSize: 'var(--code-font-size, 13px)',
    lineHeight: 'var(--diff-row-height, 20px)',
    minHeight: 'var(--diff-row-height, 20px)',
    color: 'var(--text-secondary)',
  }),
  gutter: css({
    width: 'var(--diff-gutter-width, 53px)',
    flexShrink: 0,
    paddingRight: '9px',
    textAlign: 'right',
    borderRight: '1px solid var(--hairline)',
    color: 'var(--diff-edge, var(--text-tertiary))',
    background:
      'color-mix(in srgb, var(--diff-edge, transparent) var(--diff-gutter-weight), transparent)',
  }),
  text: css({
    flex: 1,
    minWidth: 0,
    whiteSpace: 'pre-wrap',
    overflowWrap: 'anywhere',
    paddingLeft: '12px',
    paddingRight: '10px',
    background:
      'color-mix(in srgb, var(--diff-edge, transparent) var(--diff-body-weight), transparent)',
  }),
  added: css({ '--diff-edge': 'var(--diff-add)', borderLeft: '2px solid var(--diff-add)' }),
  removed: css({ '--diff-edge': 'var(--diff-remove)', borderLeft: '2px solid var(--diff-remove)' }),
  meta: css({
    minHeight: '24px',
    paddingBlock: '4px',
    fontSize: '12.5px',
    lineHeight: '16px',
    color: 'var(--text-tertiary)',
    background: 'var(--selected)',
  }),
}
