use super::ProjectContext;
use std::collections::HashMap;
use uuid::Uuid;

struct PendingDraft {
    text: String,
    project: Option<ProjectContext>,
    revision: u64,
}

/// Shared by the popup and submission callbacks. Only the matching request
/// may retire a draft; a failed older request cannot replace newer editing.
#[derive(Default)]
pub(super) struct DuoDraft {
    pub text: String,
    pub project: Option<ProjectContext>,
    revision: u64,
    pending: HashMap<Uuid, PendingDraft>,
}

pub(super) enum Recovery {
    Restored,
    RetainInChat,
}

impl DuoDraft {
    pub fn edit(&mut self, text: String) {
        self.text = text;
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn select_project(&mut self, project: Option<ProjectContext>) {
        self.project = project;
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn submit(&mut self, id: Uuid, text: String, project: Option<ProjectContext>) {
        self.revision = self.revision.wrapping_add(1);
        self.pending.insert(
            id,
            PendingDraft {
                text,
                project,
                revision: self.revision,
            },
        );
        self.text.clear();
        self.project = None;
    }

    pub fn is_pending(&self, id: Uuid) -> bool {
        self.pending.contains_key(&id)
    }

    pub fn delivered(&mut self, id: Uuid) {
        self.pending.remove(&id);
    }

    pub fn recover(&mut self, id: Uuid) -> Option<Recovery> {
        let draft = self.pending.remove(&id)?;
        if self.revision != draft.revision {
            return Some(Recovery::RetainInChat);
        }
        self.text = draft.text;
        self.project = draft.project;
        self.revision = self.revision.wrapping_add(1);
        Some(Recovery::Restored)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duo_failed_submission_recovers_text_and_project_until_delivery() {
        let mut draft = DuoDraft::default();
        let id = Uuid::new_v4();
        let project = ProjectContext {
            id: Uuid::new_v4(),
            name: "Goddard".into(),
            path: "/project".into(),
        };
        draft.submit(id, "Fix the issue".into(), Some(project.clone()));
        assert!(draft.text.is_empty());
        assert!(matches!(draft.recover(id), Some(Recovery::Restored)));
        assert_eq!(draft.text, "Fix the issue");
        assert_eq!(draft.project.as_ref().unwrap().id, project.id);
        assert_eq!(draft.project.as_ref().unwrap().path, project.path);
        assert!(draft.recover(id).is_none());
        let next = Uuid::new_v4();
        draft.submit(next, draft.text.clone(), draft.project.clone());
        draft.delivered(next);
        assert!(draft.recover(next).is_none());
        assert!(draft.text.is_empty());
    }

    #[test]
    fn duo_late_failure_cannot_clobber_newer_edit_or_submission() {
        let mut draft = DuoDraft::default();
        let old = Uuid::new_v4();
        draft.submit(old, "Old prompt".into(), None);
        draft.edit("New draft".into());
        assert!(matches!(draft.recover(old), Some(Recovery::RetainInChat)));
        assert_eq!(draft.text, "New draft");
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        // Identical text still belongs to distinct requests.
        draft.submit(first, "Same prompt".into(), None);
        draft.submit(second, "Same prompt".into(), None);
        draft.delivered(first);
        assert!(draft.recover(first).is_none());
        assert!(matches!(draft.recover(second), Some(Recovery::Restored)));
        assert_eq!(draft.text, "Same prompt");
    }
}
