package integrations

import (
	"errors"
	"os"
	"path/filepath"
	"slices"
	"sync"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// These providers read the whole MCP roster from a JSON configuration file.
// ACP providers require a separate session handshake before file fallback.
var fileProviders = []string{"claude", "copilot", "amp", "antigravity", "ohMyPi", "muse"}

type FileDelivery struct {
	ACPStdio             bool
	Home, Address, Token string
	Read                 func() ([]byte, error)
	mu                   sync.Mutex
}

func (d *FileDelivery) SupportsStdio(provider string) bool {
	return d != nil && d.ACPStdio && slices.Contains(acpProviders, provider)
}

func (d *FileDelivery) Handles(provider string) bool {
	return d != nil && slices.Contains(fileProviders, provider)
}

// Refresh reads inside the lock so concurrent starts cannot reinstall an
// older snapshot after a settings update. Failures are isolated by provider.
func (d *FileDelivery) Refresh(report func(string)) {
	d.mu.Lock()
	defer d.mu.Unlock()
	raw, err := d.snapshot()
	for _, provider := range fileProviders {
		if err != nil || d.syncProvider(provider, raw, false) != nil {
			report(provider)
		}
	}
}

func (d *FileDelivery) snapshot() ([]byte, error) {
	raw, err := d.Read()
	if err != nil {
		return nil, err
	}
	// Reject incomplete or malformed settings before pruning managed entries.
	doc, _, err := (storage.PartialDaemonSettingsCodec{}).Decode(raw)
	return doc, err
}

func (d *FileDelivery) Prepare(provider string, managed bool) error {
	d.mu.Lock()
	defer d.mu.Unlock()
	raw, err := d.snapshot()
	if err != nil {
		return err
	}
	return d.syncProvider(provider, raw, managed)
}

func (d *FileDelivery) syncProvider(provider string, raw []byte, managed bool) error {
	if !d.Handles(provider) || !filepath.IsAbs(d.Home) {
		return errors.New("invalid provider config target")
	}
	entries, err := ProviderFileEntries(raw, provider, d.Address, d.Token, false)
	if err != nil {
		return err
	}
	if managed && len(entries) > 0 {
		return errors.New("managed sessions require scoped integration delivery")
	}
	path, keys, _ := ProviderJSONTarget(d.Home, provider)
	// Refuse redirected targets and non-regular files before reading or writing
	// provider credentials. Leave user-managed links untouched.
	for target := path; target != filepath.Clean(d.Home); target = filepath.Dir(target) {
		info, err := os.Lstat(target)
		if errors.Is(err, os.ErrNotExist) {
			continue
		}
		if err != nil || (target == path && !info.Mode().IsRegular()) || (target != path && !info.IsDir()) {
			return errors.New("unsafe provider config target")
		}
	}
	return SyncJSONProviderConfig(path, keys, entries)
}

func (d *FileDelivery) Validate(current, proposed []byte, codexStdio bool) error {
	if _, _, err := (storage.PartialDaemonSettingsCodec{}).Decode(proposed); err != nil {
		return err
	}
	for _, provider := range fileProviders {
		if _, err := ProviderFileEntries(proposed, provider, d.Address, d.Token, false); err != nil {
			return err
		}
	}
	return validateStableMCPUpdate(current, proposed, codexStdio, d.Address, d.Token, d)
}
