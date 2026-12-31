package resourcebroker

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"sort"
	"strings"
	"sync"
	"time"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
)

const observationTTL = 2 * time.Second
const probeLimit = 1024 * 1024

type boundedOutput struct{ bytes.Buffer }

func (b *boundedOutput) Write(data []byte) (int, error) {
	n := len(data)
	remaining := probeLimit - b.Len()
	if remaining > len(data) {
		remaining = len(data)
	}
	if remaining > 0 {
		_, _ = b.Buffer.Write(data[:remaining])
	}
	return n, nil
}

func probe(program string, args ...string) ([]byte, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, program, args...)
	cmd.WaitDelay = time.Second
	var output boundedOutput
	cmd.Stdout = &output
	if err := subprocess.Run(ctx, cmd, "resource:probe"); err != nil {
		return nil, err
	}
	return output.Bytes(), nil
}

type probeFunc func(string, ...string) ([]byte, error)

// observeDevices performs read-only probes; a failed class remains blind so
// its resident devices cannot be granted or discarded on incomplete evidence.
func observeDevices(macos, xcrunExists bool, run probeFunc) observation {
	obs := observation{}
	if macos && xcrunExists {
		data, err := run("/usr/bin/xcrun", "simctl", "list", "devices", "booted", "--json")
		var root map[string]json.RawMessage
		if err == nil && (!utf8.Valid(data) || !validSurrogates(data) || !json.Valid(data)) {
			err = errors.New("invalid UTF-8")
		}
		if err == nil {
			// A valid non-object JSON value is a missing inventory, not a
			// failed probe, matching serde_json::Value's lookup behavior.
			_ = json.Unmarshal(data, &root)
		}
		if err != nil {
			obs.Blind = append(obs.Blind, "ios:")
			obs.Errors = append(obs.Errors, "iOS device inventory unavailable; resident acquisitions blocked")
		} else {
			var devices map[string]json.RawMessage
			if json.Unmarshal(root["devices"], &devices) != nil || devices == nil {
				obs.Blind = append(obs.Blind, "ios:")
				obs.Errors = append(obs.Errors, "iOS device inventory unavailable")
			} else {
				for _, raw := range devices {
					var items []json.RawMessage
					if json.Unmarshal(raw, &items) != nil {
						continue
					}
					for _, item := range items {
						var entry map[string]json.RawMessage
						var state, id *string
						if json.Unmarshal(item, &entry) == nil && json.Unmarshal(entry["state"], &state) == nil && state != nil && *state == "Booted" && json.Unmarshal(entry["udid"], &id) == nil && id != nil {
							obs.Devices = append(obs.Devices, "ios:"+*id)
						}
					}
				}
			}
		}
	}
	data, err := run("/bin/ps", "-axo", "comm=,args=")
	if err != nil {
		obs.Blind = append(obs.Blind, "android:")
		obs.Errors = append(obs.Errors, "Android process inventory unavailable; resident acquisitions blocked")
	} else {
		obs.Devices = append(obs.Devices, androidDevices(strings.ToValidUTF8(string(data), "\ufffd"))...)
	}
	sort.Strings(obs.Devices)
	obs.Devices = compactStrings(obs.Devices)
	return obs
}

func hostObservation() observation {
	_, err := os.Stat("/usr/bin/xcrun")
	return observeDevices(runtime.GOOS == "darwin", err == nil, probe)
}

func androidDevices(processes string) []string {
	var devices []string
	for _, line := range strings.Split(processes, "\n") {
		words := strings.Fields(line)
		if len(words) == 0 {
			continue
		}
		executable := filepath.Base(words[0])
		if executable != "emulator" && !strings.HasPrefix(executable, "qemu-system-") {
			continue
		}
		avd := ""
		found := false
		for i := 0; i+1 < len(words); i++ {
			if words[i] == "-avd" {
				avd, found = words[i+1], true
				break
			}
		}
		if !found {
			for _, word := range words {
				if strings.HasPrefix(word, "@") {
					avd, found = word[1:], true
					break
				}
			}
		}
		if !found {
			avd = "unknown"
		}
		devices = append(devices, "android:"+avd)
	}
	return devices
}

func compactStrings(values []string) []string {
	if len(values) == 0 {
		return values
	}
	out := values[:1]
	for _, value := range values[1:] {
		if value != out[len(out)-1] {
			out = append(out, value)
		}
	}
	return out
}

func unprobedObservation() observation {
	return observation{Blind: []string{"ios:", "android:"}, Errors: []string{"device inventory not probed"}}
}
func cloneObservation(o observation) observation {
	return observation{Devices: append([]string(nil), o.Devices...), Blind: append([]string(nil), o.Blind...), Errors: append([]string(nil), o.Errors...)}
}

type observationCache struct {
	mu    sync.Mutex
	at    time.Time
	value observation
}

func (c *observationCache) cached(observe func() observation) observation {
	c.mu.Lock()
	defer c.mu.Unlock()
	if !c.at.IsZero() && time.Since(c.at) < observationTTL {
		return cloneObservation(c.value)
	}
	c.value = cloneObservation(observe())
	c.at = time.Now()
	return cloneObservation(c.value)
}
func (c *observationCache) ready() observation {
	if !c.mu.TryLock() {
		return unprobedObservation()
	}
	defer c.mu.Unlock()
	if !c.at.IsZero() && time.Since(c.at) < observationTTL {
		return cloneObservation(c.value)
	}
	return unprobedObservation()
}
