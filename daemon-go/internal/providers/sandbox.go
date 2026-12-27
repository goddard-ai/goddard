package providers

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
)

func SandboxGuestFor(provider string) (SandboxGuest, error) {
	if guest, ok := sandboxGuests[provider]; ok {
		return guest, nil
	}
	names := map[string]string{"antigravity": "Antigravity CLI", "copilot": "GitHub Copilot", "deepSeek": "DeepSeek Harness", "openCode": "OpenCode", "openCode2": "OpenCode", "muse": "Muse Code"}
	if name := names[provider]; name != "" {
		return SandboxGuest{}, errors.New(name + " cannot run in the sandbox VM")
	}
	return SandboxGuest{}, errors.New("unknown provider")
}

func SandboxHome(dataDir, provider string) string {
	return filepath.Join(dataDir, "sandbox-homes", strings.ToLower(provider))
}

// SandboxSignedIn checks only presence. The provider owns credential formats.
func SandboxSignedIn(dataDir, provider string) (bool, error) {
	if _, _, ok := providerCommand(provider); !ok {
		return false, errors.New("unknown provider")
	}
	home := SandboxHome(dataDir, provider)
	for _, relative := range sandboxGuests[provider].AuthPaths {
		path := filepath.Join(home, relative)
		info, err := os.Stat(path)
		if err != nil {
			continue
		}
		if info.Mode().IsRegular() {
			return true, nil
		}
		if !info.IsDir() {
			continue
		}
		dir, err := os.Open(path)
		if err != nil {
			continue
		}
		names, _ := dir.Readdirnames(1)
		dir.Close()
		if len(names) != 0 {
			return true, nil
		}
	}
	return false, nil
}
