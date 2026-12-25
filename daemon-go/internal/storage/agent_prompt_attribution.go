package storage

import (
	"fmt"
	"strings"
)

type agentPromptSenderEvidence struct {
	id, title, autoTitle, sideChat string
	exists                         bool
}

// The caller holds s.mu. Only metadata used by the provider envelope is
// captured, so unrelated streaming changes do not invalidate a submission.
func (s *LiveSessions) agentPromptSenderLocked(id string) agentPromptSenderEvidence {
	session := s.sessions[id]
	return agentPromptSenderEvidence{id: id, exists: session != nil, title: jsonString(session["title"]), autoTitle: jsonString(session["auto_title"]), sideChat: jsonString(session["side_chat_of"])}
}

func (s *LiveSessions) agentPromptSender(id string) agentPromptSenderEvidence {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.agentPromptSenderLocked(id)
}

func agentPromptEnvelope(target string, sender agentPromptSenderEvidence, prompt string) string {
	relation := "the agent of another Goddard task"
	if sender.exists && sender.sideChat == target {
		relation = "your side chat"
	}
	origin := fmt.Sprintf("%s (task id %s)", relation, sender.id)
	if sender.exists {
		title := sender.title
		if title == "New task" || strings.TrimSpace(title) == "" {
			title = sender.autoTitle
			if strings.TrimSpace(title) == "" {
				title = "New task"
			}
		}
		title = strings.Join(strings.Fields(title), " ")
		if title != "" {
			origin = fmt.Sprintf("%s \"%s\" (task id %s)", relation, title, sender.id)
		}
	}
	return fmt.Sprintf("The message below is from %s, sent through `goddard-agent` on the user's behalf — the user can see this exchange. To send a message back, run `goddard-agent prompt %s --text '<reply>'`.\n\n%s", origin, sender.id, prompt)
}
