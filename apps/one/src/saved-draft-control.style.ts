import { css } from '../styled-system/css/index.mjs'
import dialog from './git-commit-dialog.style'
export default {
  ...dialog,
  badge: css({
    height: '18px',
    minWidth: '18px',
    alignSelf: 'center',
    paddingX: '4px',
    border: 0,
    borderRadius: '999px',
    background: 'var(--selected)',
    color: 'var(--text-secondary)',
    fontSize: '11px',
    fontWeight: 600,
    _hover: { background: 'var(--hover)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  row: css({
    display: 'block',
    width: '100%',
    padding: '12px 16px',
    whiteSpace: 'pre-wrap',
    overflowWrap: 'anywhere',
    textAlign: 'left',
    background: 'transparent',
    color: 'var(--text)',
    border: 0,
    borderTop: '1px solid var(--hairline)',
    _hover: { background: 'var(--hover)' },
    _focusVisible: { background: 'var(--selected)' },
  }),
}
