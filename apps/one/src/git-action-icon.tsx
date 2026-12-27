import styles from './git-action-icon.style'
import type { CommitAction } from './git-dialog-actions'

export function GitActionIcon({
  name,
  size = 15,
}: {
  name:
    CommitAction | 'circle-check' | 'archive' | 'merge' | 'expand' | 'collapse' | 'branch' | 'check' | 'loading' | 'sync' | 'down' | 'close' | 'copy' | 'download'
  size?: number
}) {
  return (
    <svg
      className={name === 'loading' ? styles.loading : undefined}
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {name === 'circle-check' ? (
        <><circle cx="12" cy="12" r="10" /><path d="m9 12 2 2 4-4" /></>
      ) : name === 'archive' ? (
        <><rect x="3" y="3" width="18" height="4" rx="1" /><path d="M5 7v12a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V7M10 12h4" /></>
      ) : name === 'merge' ? (
        <><circle cx="18" cy="18" r="3" /><circle cx="6" cy="6" r="3" /><path d="M6 21V9a9 9 0 0 0 9 9" /></>
      ) : name === 'expand' ? (
        <path d="m9 18 6-6-6-6" />
      ) : name === 'collapse' ? (
        <path d="m6 9 6 6 6-6" />
      ) : name === 'close' ? (
        <path d="M18 6 6 18M6 6l12 12" />
      ) : name === 'download' ? (
        <>
          <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" />
          <path d="m7 10 5 5 5-5" />
          <path d="M12 15V3" />
        </>
      ) : name === 'copy' ? (
        <>
          <rect x="8" y="8" width="14" height="14" rx="2" />
          <path d="M16 8V4a2 2 0 0 0-2-2H4a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h4" />
        </>
      ) : name === 'branch' ? (
        <>
          <path d="M6 3v12m12-6a9 9 0 0 1-9 9" />
          <circle cx="18" cy="6" r="3" />
          <circle cx="6" cy="18" r="3" />
        </>
      ) : name === 'check' ? (
        <path d="M20 6 9 17l-5-5" />
      ) : name === 'generate' ? (
        <path d="M12 2c1.5 7 3 8.5 10 10-7 1.5-8.5 3-10 10-1.5-7-3-8.5-10-10 7-1.5 8.5-3 10-10Z" />
      ) : name === 'commit' ? (
        <>
          <circle cx="12" cy="12" r="4" />
          <path d="M2 12h6m8 0h6" />
        </>
      ) : name === 'sync' ? (
        <path d="M3 12a9 9 0 1 1 9 9 9 9 0 0 1-6.36-2.64M21 3v9h-9" />
      ) : name === 'down' ? (
        <path d="M12 5v14m-7-7 7 7 7-7" />
      ) : name === 'loading' ? (
        <path d="M21 12a9 9 0 1 1-9-9" />
      ) : (
        <path d="M6 18a5 5 0 0 1-.5-9.93A7 7 0 0 1 19 9a4.5 4.5 0 0 1 0 9M12 22V11m-4 4 4-4 4 4" />
      )}
    </svg>
  )
}

export function FileManagerIcon({ className }: { className: string }) {
  return (
    <svg className={className} viewBox="0 0 16 16" aria-hidden="true">
      <path
        fill="currentColor"
        fillRule="evenodd"
        clipRule="evenodd"
        d="M4.75488 2.1416C5.30942 2.14164 5.74594 2.23705 6.11816 2.38965C6.48323 2.53934 6.76728 2.73817 7.00391 2.9043L7.02148 2.91699C7.47057 3.23238 7.8162 3.47463 8.55176 3.47461H11.333C12.7194 3.47484 13.8311 4.61217 13.8311 6L13.875 6.38281H13.8594C14.8729 6.38292 15.5982 7.3629 15.3018 8.33203L14.0068 12.5586C13.7703 13.3297 13.0576 13.8563 12.251 13.8564H3.83984C3.4199 13.8564 3.04144 13.7174 2.73828 13.4883L2.67383 13.4346C1.99907 12.9811 1.55577 12.2065 1.55566 11.3311L0.941406 4.66699C0.941406 3.2792 2.05315 2.1419 3.43945 2.1416H4.75488ZM4.7627 7.42969C4.56039 7.42972 4.3807 7.5625 4.32129 7.75586L3.08594 11.7891C2.96123 12.1965 3.18214 12.6072 3.54883 12.7529C3.63476 12.7768 3.74102 12.7958 3.88184 12.8086H12.251C12.5974 12.8085 12.9033 12.5821 13.0049 12.251L14.2998 8.02539C14.3901 7.72947 14.1688 7.42979 13.8594 7.42969H4.7627ZM3.43945 3.19141C2.64724 3.1917 1.99121 3.84481 1.99121 4.66699L2.49316 10.1201L3.32031 7.44922C3.51452 6.81571 4.10008 6.38284 4.7627 6.38281H12.8252L12.7812 6C12.7812 5.22902 12.2045 4.607 11.4795 4.53223L11.333 4.52441H8.55176C8.05756 4.52442 7.64464 4.44062 7.2666 4.2793C6.91453 4.12896 6.6274 3.92345 6.41797 3.77637L6.40039 3.76367C6.16212 3.59639 5.96404 3.46151 5.71973 3.36133C5.54113 3.28812 5.32754 3.2289 5.05176 3.2041L4.75488 3.19141H3.43945Z"
      />
    </svg>
  )
}
