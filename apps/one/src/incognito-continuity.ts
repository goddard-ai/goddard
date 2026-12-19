import type {
  AgentSession,
  Project,
  ResponsePayload,
  WakuClient,
} from "@waku/client";

type Catalog = Extract<ResponsePayload, { type: "taskState" }>;

/** Memory-only recovery for private tasks belonging to one daemon identity. */
export function createIncognitoContinuity() {
  const snapshots = new Map<string, AgentSession>();
  const projects = new Map<string, Project>();
  let revision = 0;

  function invalidate() {
    revision++;
  }

  async function reconcile(
    client: WakuClient,
    catalog: Catalog,
    fresh: boolean,
    current: () => boolean,
  ): Promise<Catalog> {
    const generation = ++revision;
    const valid = () => current() && revision === generation;
    const ids = new Set(catalog.sessions.map((session) => session.id));
    for (const session of catalog.sessions) {
      if (!session.incognito) snapshots.delete(session.id);
      else {
        const project = catalog.projects.find(
          (item) => item.id === session.project_id,
        );
        if (project) projects.set(project.id, project);
      }
    }
    if (!fresh) {
      for (const id of snapshots.keys()) if (!ids.has(id)) snapshots.delete(id);
    } else {
      const missing = [...snapshots.values()].filter(
        (session) => !ids.has(session.id),
      );
      if (missing.length) {
        if (!valid()) return catalog;
        const saved = await client.request({
          type: "saveTaskState",
          projects: [...new Set(missing.map((session) => session.project_id))]
            .filter(
              (id) => !catalog.projects.some((project) => project.id === id),
            )
            .flatMap((id) => (projects.get(id) ? [projects.get(id)!] : [])),
          liveSessionIds: [...ids, ...missing.map((session) => session.id)],
          sessions: missing,
          sessionTails: [],
        });
        if (!valid()) return catalog;
        if (saved.type !== "taskStateSaved")
          throw new Error("Could not restore temporary tasks.");
        const loaded = await client.request({ type: "loadTaskState" });
        if (!valid()) return catalog;
        if (loaded.type !== "taskState")
          throw new Error("Could not reload temporary tasks.");
        catalog = loaded;
      }
    }
    // A list row and a bounded transcript window are not complete sessions.
    // Hydration runs off the catalog path; late replies cannot revive deletions.
    for (const task of catalog.sessions) {
      if (!task.incognito) continue;
      void client
        .request({ type: "hydrateSession", sessionId: task.id })
        .then((reply) => {
          if (!valid() || reply.type !== "session") return;
          const session = reply.session;
          if (
            session?.id === task.id &&
            session.incognito &&
            session.detail_loaded !== false &&
            (session.messages.length > 0 ||
              session.turns.length > 0 ||
              session.provider_cursor != null)
          )
            snapshots.set(task.id, session);
        })
        .catch(() => {});
    }
    return catalog;
  }

  return { reconcile, invalidate };
}
