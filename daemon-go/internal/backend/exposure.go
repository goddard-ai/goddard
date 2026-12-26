package backend

import (
	"context"
	"encoding/json"
	"errors"
	"net"
	"net/url"
	"slices"
	"strconv"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type ExposureConfig struct {
	Port           uint16   `json:"port"`
	Token          string   `json:"token"`
	AllowedOrigins []string `json:"allowedOrigins"`
}

// ExposureBackend handles the listener command after Dispatcher has checked
// that the caller used the listener's primary credential.
type ExposureBackend struct {
	Set      func(*ExposureConfig) (*uint16, error)
	Fallback transport.RequestBackend
}

func (b ExposureBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	if string(fields["type"]) != `"setDaemonExposure"` {
		return b.Fallback.Handle(ctx, request, agent)
	}
	if agent != "" || b.Set == nil {
		return nil, errors.New("daemon exposure is unavailable")
	}
	fields, err = exactObject(request.Command, "type", "exposure")
	if err != nil {
		return nil, err
	}
	var config *ExposureConfig
	if raw := fields["exposure"]; len(raw) != 0 && string(raw) != "null" {
		options, err := exactObject(raw, "port", "token", "allowedOrigins")
		if err != nil {
			return nil, err
		}
		config = &ExposureConfig{}
		var port *uint16
		if json.Unmarshal(options["port"], &port) != nil || port == nil ||
			json.Unmarshal(options["token"], &config.Token) != nil || strings.TrimSpace(config.Token) == "" {
			return nil, errors.New("daemon exposure requires a valid port and authentication token")
		}
		config.Port = *port
		if raw := options["allowedOrigins"]; len(raw) != 0 {
			var origins []string
			if json.Unmarshal(raw, &origins) != nil || origins == nil {
				return nil, errors.New("allowed browser origins must be a list")
			}
			for _, origin := range origins {
				normalized, err := exposureOrigin(origin)
				if err != nil {
					return nil, err
				}
				if !slices.Contains(config.AllowedOrigins, normalized) {
					config.AllowedOrigins = append(config.AllowedOrigins, normalized)
				}
			}
		}
	}
	port, err := b.Set(config)
	if err != nil {
		return nil, err
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "exposure", "port": port}})
}

func exposureOrigin(value string) (string, error) {
	invalid := errors.New("browser origin must be an exact HTTP or HTTPS origin")
	u, err := url.Parse(value)
	if err != nil || (u.Scheme != "http" && u.Scheme != "https") || u.Hostname() == "" ||
		u.User != nil || u.ForceQuery || u.RawQuery != "" || strings.Contains(value, "#") ||
		(u.Path != "" && u.Path != "/") || strings.Contains(u.Host, "%") {
		return "", invalid
	}
	host := strings.ToLower(u.Hostname())
	if strings.Contains(host, ":") {
		if net.ParseIP(host) == nil {
			return "", invalid
		}
		host = "[" + host + "]"
	}
	port := u.Port()
	if port != "" {
		value, err := strconv.ParseUint(port, 10, 16)
		if err != nil {
			return "", invalid
		}
		if (u.Scheme == "http" && value != 80) || (u.Scheme == "https" && value != 443) {
			host += ":" + strconv.FormatUint(value, 10)
		}
	}
	return u.Scheme + "://" + host, nil
}
