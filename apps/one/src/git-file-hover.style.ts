import { css } from '../styled-system/css/index.mjs'

const header = {
  display: 'flex',
  alignItems: 'center',
  borderBottom: '1px solid var(--hairline)',
  color: 'var(--text-secondary)',
  fontSize: '12.5px',
} as const
const path = {
  flex: 1,
  minWidth: 0,
  overflow: 'hidden',
  textOverflow: 'ellipsis',
  whiteSpace: 'nowrap',
  fontWeight: 500,
} as const

export default {
  row: css({ display: 'flex', alignItems: 'center' }),
  card: css({
    position: 'fixed',
    zIndex: 40,
    overflow: 'hidden',
    borderRadius: '12px',
    border: '1px solid var(--hairline)',
    background: 'var(--raised)',
    boxShadow: '0 8px 24px rgba(0,0,0,0.22)',
    color: 'var(--text)',
  }),
  header: css({ ...header, height: '30px', gap: '6px', paddingX: '10px' }),
  turnHeader: css({
    ...header,
    height: '32px',
    gap: '8px',
    paddingX: '12px',
    color: 'var(--text)',
    '& > span': { fontSize: '12.5px' },
  }),
  path: css(path),
  pathButton: css({
    ...path,
    background: 'transparent',
    color: 'inherit',
    border: 0,
    padding: 0,
    textAlign: 'left',
    _hover: { textDecoration: 'underline' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  additions: css({ color: 'var(--diff-add)', fontSize: '11px' }),
  deletions: css({ color: 'var(--diff-remove)', fontSize: '11px' }),
  status: css({
    height: '72px',
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
    padding: '0 12px',
    color: 'var(--text-tertiary)',
    fontSize: '12px',
  }),
  raw: css({
    maxHeight: '330px',
    overflow: 'auto',
    whiteSpace: 'pre',
    fontFamily: 'var(--code-font-family, monospace)',
    fontSize: 'var(--code-font-size, 13px)',
    margin: '0',
    padding: '10px',
  }),
  body: css({ paddingBottom: '12px', minWidth: 0 }),
  list: css({ overflowY: 'auto', minWidth: 0 }),
  note: css({ padding: '4px 12px', color: 'var(--text-tertiary)', fontSize: '12.5px' }),
}
