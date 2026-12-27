import { css } from '../styled-system/css/index.mjs'

const viewport = {
  minWidth: 0,
  maxHeight: '400px',
  overflowY: 'auto',
  overscrollBehaviorY: 'contain',
  _focusVisible: { outline: '2px solid var(--accent)', outlineOffset: '-2px' },
} as const
const panel = {
  borderTop: '1px solid var(--hairline)',
  padding: '8px 12px',
  minWidth: 0,
  color: 'var(--text-secondary)',
} as const
const fade = {
  position: 'absolute',
  left: 0,
  width: '100%',
  height: '18px',
  pointerEvents: 'none',
} as const
export default {
  frame: css({ position: 'relative', minWidth: 0 }),
  fadeTop: css({
    ...fade,
    top: 0,
    background: 'linear-gradient(180deg, var(--activity-surface), transparent)',
  }),
  fadeBottom: css({
    ...fade,
    bottom: 0,
    background: 'linear-gradient(180deg, transparent, var(--activity-surface))',
  }),
  reasoning: css({
    ...panel,
    ...viewport,
    fontSize: 'calc(13.5px * var(--ui-font-scale, 1))',
    lineHeight: 'calc(19.5px * var(--ui-font-scale, 1))',
  }),
  output: css({ ...viewport, padding: '4px 8px 4px 0' }),
  details: css({
    ...panel,
    display: 'flex',
    flexDirection: 'column',
    gap: '8px',
    fontFamily: 'var(--code-font-family, monospace)',
    fontSize: 'var(--code-font-size, 13px)',
    lineHeight: 'calc(var(--code-font-size, 13px) * 1.5)',
  }),
  metadata: css({ display: 'flex', gap: '8px', alignItems: 'flex-start', minWidth: 0 }),
  key: css({ flexShrink: 0, color: 'var(--text-tertiary)' }),
  text: css({
    font: 'inherit',
    margin: 0,
    whiteSpace: 'pre-wrap',
    overflowWrap: 'anywhere',
    minWidth: 0,
  }),
  section: css({ display: 'flex', flexDirection: 'column', gap: '3px', minWidth: 0 }),
  header: css({
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'space-between',
    height: '20px',
    fontWeight: 500,
  }),
  copy: css({
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
    width: '20px',
    height: '20px',
    border: 0,
    padding: 0,
    borderRadius: '5px',
    color: 'var(--text-ghost)',
    background: 'transparent',
    _hover: { background: 'var(--selected)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
}
