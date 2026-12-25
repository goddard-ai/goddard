package boss

import (
	"encoding/json"
	"errors"
	"fmt"
)

// CoordinatorPersonaPrefix renders the saved coordinator persona from the
// roster revision that the caller will certify when recording the prompt.
func CoordinatorPersonaPrefix(raw json.RawMessage, task string) (string, error) {
	var roster struct {
		SessionID string
		PersonaID string
		Identity  struct{ Name string }
		Personas  []struct{ ID, Markdown string }
	}
	if err := json.Unmarshal(raw, &roster); err != nil {
		return "", err
	}
	if roster.SessionID != task || task == "" {
		return "", errors.New("desktop runtime access requires the active Boss chat")
	}
	for _, persona := range roster.Personas {
		if persona.ID == roster.PersonaID && persona.ID != "" {
			return fmt.Sprintf("<boss-persona>\n%s\n\nYou are %s, the boss for this daemon.\n</boss-persona>\n\n", persona.Markdown, roster.Identity.Name), nil
		}
	}
	return "", errors.New("active Boss persona is unavailable")
}
