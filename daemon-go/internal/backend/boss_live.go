package backend

import (
	"context"
	"encoding/json"
	"errors"
	"net/url"
	"strings"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func (b *BossViewBackend) liveRequest(ctx context.Context, caller, kind string, raw json.RawMessage) (json.RawMessage, error) {
	if b.Enabled == nil || !b.Enabled(ctx) {
		return nil, errors.New("Boss is disabled by the experiment setting")
	}
	if b.WithBossState == nil || b.Hub == nil || b.Activate == nil {
		return nil, errors.New("Boss service is unavailable")
	}
	denied := "only the boss or a human can speak"
	if kind == "browse" {
		denied = "only the boss or a human can open browser tabs for the user"
	}
	if err := b.Activate(ctx); err != nil {
		return nil, err
	}
	var result map[string]any
	err := b.WithBossState(ctx, caller, denied, func(state json.RawMessage) error {
		id, err := wireuuid.New()
		if err != nil {
			return err
		}
		if kind == "speak" {
			fields, err := bossOperationFields(raw, "type", "parts")
			if err != nil {
				return err
			}
			var parts []string
			if json.Unmarshal(fields["parts"], &parts) != nil || len(parts) < 1 || len(parts) > 8 {
				return errors.New("speak takes between 1 and 8 parts")
			}
			total := 0
			for n, part := range parts {
				parts[n] = strings.TrimSpace(part)
				size := utf8.RuneCountInString(parts[n])
				if size == 0 {
					return errors.New("speak parts cannot be empty")
				}
				if size > 160 {
					return errors.New("a speak part exceeds 160 characters")
				}
				total += size
			}
			if total > 480 {
				return errors.New("speak exceeds 480 characters")
			}
			delivered := b.Hub.BroadcastBossSpeech(id, parts, transport.SubscriptionFromContext(ctx))
			result = map[string]any{"type": kind, "delivered": delivered}
			return nil
		}
		fields, err := bossOperationFields(raw, "type", "url", "title")
		if err != nil {
			return err
		}
		var link string
		var title *string
		if json.Unmarshal(fields["url"], &link) != nil {
			return errors.New("invalid browser URL")
		}
		if fields["title"] != nil && json.Unmarshal(fields["title"], &title) != nil {
			return errors.New("invalid browser title")
		}
		parsed, err := url.Parse(link)
		if err != nil || parsed.Scheme == "" {
			return errors.New("invalid browser URL")
		}
		if parsed.Scheme != "http" && parsed.Scheme != "https" || parsed.Hostname() == "" {
			return errors.New("browser URLs must use http or https")
		}
		session := caller
		if session == "" {
			var roster struct{ SessionID string }
			if len(state) > 0 && json.Unmarshal(state, &roster) != nil {
				return errors.New("invalid Boss state")
			}
			session, err = wireuuid.Normalize(roster.SessionID)
			if err != nil {
				return errors.New("open the boss before browsing")
			}
		}
		b.Hub.BroadcastBossBrowse(id, session, link, title)
		result = map[string]any{"type": kind, "sessionId": session, "url": link, "title": title}
		return nil
	})
	if err != nil {
		return nil, err
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "boss", "result": result}})
}
