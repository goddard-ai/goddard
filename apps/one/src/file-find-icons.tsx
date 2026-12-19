const paths = {
  up: 'm5 12 7-7 7 7 M12 19V5',
  down: 'M12 5v14 m7-7-7 7-7-7',
  close: 'm6 6 12 12M18 6 6 18',
  case: 'm3 15 4-8 4 8 M4 13h6 M21 9v6',
  word: 'M10 9v6 M14 7v8 M22 17v1c0 .5-.5 1-1 1H3c-.5 0-1-.5-1-1v-1',
  regex:
    'M17 3v10 m-4.33-7.5 8.66 5 m-8.66 0 8.66-5 M9 17a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v2a2 2 0 0 0 2 2h2a2 2 0 0 0 2-2v-2z',
  right: 'm9 6 6 6-6 6',
  expand: 'm6 9 6 6 6-6',
  replace:
    'M14 4a2 2 0 0 1 2-2 M16 10a2 2 0 0 1-2-2 M20 2a2 2 0 0 1 2 2 M22 8a2 2 0 0 1-2 2 M3 7l3 3 3-3 M6 10V5a3 3 0 0 1 3-3h1 M4 14h4a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-4a2 2 0 0 1 2-2',
  all: 'M14 4a2 2 0 0 1 2-2 M16 10a2 2 0 0 1-2-2 M20 2a2 2 0 0 1 2 2 M22 8a2 2 0 0 1-2 2 M3 7l3 3 3-3 M6 10V5a3 3 0 0 1 3-3h1 M4 14h4a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-4a2 2 0 0 1 2-2 M14 14c1.1 0 2 .9 2 2v4c0 1.1-.9 2-2 2 M20 14c1.1 0 2 .9 2 2v4c0 1.1-.9 2-2 2',
} as const

export function FileFindIcon({ name }: { name: keyof typeof paths }) {
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d={paths[name]} />
      {name === 'case' && <circle cx="18" cy="12" r="3" />}
      {name === 'word' && (
        <>
          <circle cx="7" cy="12" r="3" />
          <circle cx="17" cy="12" r="3" />
        </>
      )}
    </svg>
  )
}
