import { css } from '../styled-system/css/index.mjs'

export default {
  panel: css({ display: 'flex', flexDirection: 'column', gap: '8px', minHeight: 0 }),
  tabs: css({ flex: 1, display: 'flex', flexDirection: 'column', gap: '8px', minHeight: 0 }),
  tabList: css({ display: 'flex', gap: '4px', overflowX: 'auto', flexShrink: 0 }),
  tab: css({
    padding: '4px 6px', background: 'transparent', border: 0, borderRadius: '5px',
    color: 'var(--text-secondary)', whiteSpace: 'nowrap',
    '&[aria-selected="true"]': { background: 'var(--selected)', color: 'var(--text)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  tabPanel: css({ flex: 1, minHeight: 0, '&:not([hidden])': { display: 'flex', flexDirection: 'column' } }),
  panelText: css({
    flex: 1, minHeight: 0, padding: '8px',
    background: 'var(--inset)', color: 'var(--text)', border: '1px solid var(--hairline)',
    borderRadius: '8px', fontFamily: 'inherit', fontSize: '12.5px',
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  root: css({ display: 'flex', flexDirection: 'column', alignItems: 'flex-end', gap: '6px', minWidth: 0 }),
  chip: css({
    display: 'inline-flex', alignItems: 'center', gap: '5px', height: '24px',
    paddingInlineStart: '6px', paddingInlineEnd: '10px',
    border: '1px solid var(--hairline)', borderRadius: '8px', background: 'var(--inset)',
    color: 'var(--text-secondary)', fontSize: '12.5px', cursor: 'pointer',
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  preview: css({
    maxWidth: 'min(340px, calc(100vw - 16px))', padding: '5px 7px',
    border: '1px solid var(--hairline)', borderRadius: '8px', background: 'var(--raised)',
    color: 'var(--text-secondary)', fontSize: '12px', lineHeight: '16px',
    whiteSpace: 'pre-wrap', overflowWrap: 'anywhere', boxShadow: 'md',
  }),
  body: css({
    maxWidth: 'min(540px, 100%)', maxHeight: '240px', overflowY: 'auto', margin: 0,
    padding: '8px 10px', border: '1px solid var(--hairline)', borderRadius: '9px',
    background: 'var(--inset)', color: 'var(--text-secondary)', fontFamily: 'inherit',
    fontSize: '12.5px', whiteSpace: 'pre-wrap', overflowWrap: 'anywhere',
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
}
