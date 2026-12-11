import type { OneProjectOptions } from 'one'

export default {
  app: {
    name: 'Goddard',
  },
  router: {
    root: 'app',
    ignoredRouteFiles: ['**/*.style.ts', '**/*.style.tsx'],
  },
} satisfies OneProjectOptions
