package backend

import (
	"context"
	"net/http"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
)

type openCodeClient struct {
	request func(string, string, []byte, int64) ([]byte, bool)
	close   func()
}

const openCodeCatalogLimit = 4 << 20

func attachOpenCode(ctx context.Context) *openCodeClient {
	client := providers.AttachOpenCode(ctx)
	if client == nil {
		return nil
	}
	return &openCodeClient{request: client.Request, close: client.Close}
}

// discoverOpenCodeCatalog attaches read-only; it never launches the service.
// Only loopback URLs are accepted so a stale or forged registration cannot
// send the service credential to a remote host.
func discoverOpenCodeCatalog(ctx context.Context, tr providers.Translate) ([]providers.Model, []providers.AgentPreset) {
	reader := attachOpenCode(ctx)
	if reader == nil {
		return nil, nil
	}
	defer reader.close()
	var models []providers.Model
	var presets []providers.AgentPreset
	if raw, ok := reader.get("/api/model", openCodeCatalogLimit); ok {
		models, _ = providers.ParseOpenCodeModels(raw, tr)
	}
	if raw, ok := reader.get("/api/agent", openCodeCatalogLimit); ok {
		if values, valid := providers.ParseOpenCodePresets(raw); valid {
			presets = values
		}
	}
	return models, presets
}

func (c *openCodeClient) get(path string, limit int64) ([]byte, bool) {
	return c.request(http.MethodGet, path, nil, limit)
}
