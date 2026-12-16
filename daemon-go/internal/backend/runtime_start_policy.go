package backend

import "github.com/goddard-ai/goddard/daemon-go/internal/transport"

// Backends delegate unrecognized commands; pass start ownership through the
// same chain so the transport cannot retire an existing runtime prematurely.
func runtimeStartManaged(next transport.RequestBackend) bool {
	owner, ok := next.(interface{ ManagesRuntimeStart() bool })
	return ok && owner.ManagesRuntimeStart()
}
func (b *CatalogBackend) ManagesRuntimeStart() bool           { return runtimeStartManaged(b.Fallback) }
func (b *FixtureMetadataBackend) ManagesRuntimeStart() bool   { return runtimeStartManaged(b.Fallback) }
func (b *HydrationBackend) ManagesRuntimeStart() bool         { return runtimeStartManaged(b.Fallback) }
func (b *TranscriptFindBackend) ManagesRuntimeStart() bool    { return runtimeStartManaged(b.Fallback) }
func (b *TranscriptPayloadBackend) ManagesRuntimeStart() bool { return runtimeStartManaged(b.Fallback) }
func (b *TranscriptWindowBackend) ManagesRuntimeStart() bool  { return runtimeStartManaged(b.Fallback) }

func (b *ScratchBackend) ManagesRuntimeStart() bool { return runtimeStartManaged(b.Fallback) }
