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
	Goose                bool
	Bridge               bool
	HTTP                 *Capabilities
	ACPStdio             bool
	Home, Address, Token string
	Read                 func() ([]byte, error)
	mu                   sync.Mutex
}

func (d *FileDelivery) SupportsBridge(provider string) bool {
	return d != nil && d.Bridge && (provider == "deepSeek" || provider == "openCode" || provider == "openCode2")
}

func (d *FileDelivery) LaunchBridge(provider string) (storage.MCPLaunch, error) {
	if !d.SupportsBridge(provider) {
		return storage.MCPLaunch{}, errors.New("bridge MCP delivery is unavailable")
	}
	raw, err := d.snapshot()
	if err != nil {
		return storage.MCPLaunch{}, err
	}
	return selectMCPServers(raw, provider, provider == "deepSeek", true, d.Address, d.Token)
}

func (d *FileDelivery) SupportsStdio(provider string) bool {
	return d != nil && d.ACPStdio && (slices.Contains(acpProviders, provider) || d.Goose && provider == "goose")
}

func (d *FileDelivery) Handles(provider string) bool {
	return d != nil && (slices.Contains(fileProviders, provider) || d.HTTP != nil && d.SupportsStdio(provider) && provider != "goose")
}

func (d *FileDelivery) providers() []string {
	if d.HTTP != nil && d.ACPStdio {
		return slices.Concat(fileProviders, acpProviders)
	}
	return fileProviders
}

// RecordHTTP switches future launches to the negotiated transport. The
// fallback file must follow the latest settings, even if the cache write fails.
func (d *FileDelivery) RecordHTTP(provider string, supported bool) error {
	if d.HTTP == nil || !d.SupportsStdio(provider) {
		return nil
	}
	var syncErr error
	err := d.HTTP.Record(provider, supported, func(provider string) { syncErr = d.Prepare(provider, false) })
	return errors.Join(err, syncErr)
}

func (d *FileDelivery) LaunchACP(provider string, managed bool) (storage.MCPLaunch, error) {
	d.mu.Lock()
	defer d.mu.Unlock()
	raw, err := d.snapshot()
	if err != nil {
		return storage.MCPLaunch{}, err
	}
	launch, err := selectMCPServers(raw, provider, d.SupportsStdio(provider), d.HTTP != nil && d.SupportsStdio(provider), d.Address, d.Token)
	if err != nil {
		return storage.MCPLaunch{}, err
	}
	if managed && launch.Configured() {
		return storage.MCPLaunch{}, errors.New("managed sessions require scoped integration delivery")
	}
	if d.Handles(provider) {
		if err = d.syncProvider(provider, raw, managed); err != nil {
			return storage.MCPLaunch{}, err
		}
	}
	return launch, nil
}

// Refresh reads inside the lock so concurrent starts cannot reinstall an
// older snapshot after a settings update. Failures are isolated by provider.
func (d *FileDelivery) Refresh(report func(string)) {
	d.mu.Lock()
	defer d.mu.Unlock()
	raw, err := d.snapshot()
	for _, provider := range d.providers() {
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
	entries, err := ProviderFileEntries(raw, provider, d.Address, d.Token, d.HTTP != nil && d.HTTP.Supports(provider))
	if err != nil {
		return err
	}
	if managed && len(entries) > 0 {
		return errors.New("managed sessions require scoped integration delivery")
	}
	path, keys, ok := ProviderJSONTarget(d.Home, provider)
	if provider == "grok" {
		path = filepath.Join(d.Home, ".grok", "config.toml")
	} else if !ok {
		return errors.New("unknown provider config path")
	}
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
	if provider == "grok" {
		return SyncGrokProviderConfig(path, entries)
	}
	return SyncJSONProviderConfig(path, keys, entries)
}

func (d *FileDelivery) Validate(current, proposed []byte, codexStdio bool) error {
	if _, _, err := (storage.PartialDaemonSettingsCodec{}).Decode(proposed); err != nil {
		return err
	}
	for _, provider := range d.providers() {
		if d.SupportsStdio(provider) {
			if _, err := selectMCPServers(proposed, provider, true, d.HTTP != nil, d.Address, d.Token); err != nil {
				return err
			}
		}
		if _, err := ProviderFileEntries(proposed, provider, d.Address, d.Token, false); err != nil {
			return err
		}
	}
	if d.SupportsStdio("goose") {
		if _, err := selectMCPServers(proposed, "goose", true, d.HTTP != nil, d.Address, d.Token); err != nil {
			return err
		}
	}
	if d.Bridge {
		for _, provider := range []string{"deepSeek", "openCode"} {
			if _, err := selectMCPServers(proposed, provider, provider == "deepSeek", true, d.Address, d.Token); err != nil {
				return err
			}
		}
	}
	return validateStableMCPUpdate(current, proposed, codexStdio, d.Address, d.Token, d)
}
