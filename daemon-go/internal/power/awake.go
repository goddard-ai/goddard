// Package power owns the daemon's host sleep assertion.
package power

import (
	"encoding/json"
	"io"
	"sync"
)

type Awake struct {
	mu      sync.Mutex
	acquire func(io.Writer) func()
	log     io.Writer
	release func()
	closed  bool
}

func New(log io.Writer) *Awake { return &Awake{acquire: acquire, log: log} }

// Apply is called at startup and only after a successful settings write.
func (a *Awake) Apply(raw []byte) error {
	var settings struct {
		Enabled bool `json:"keep_awake"`
	}
	if err := json.Unmarshal(raw, &settings); err != nil {
		return err
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || settings.Enabled == (a.release != nil) {
		return nil
	}
	if settings.Enabled {
		a.release = a.acquire(a.log)
	} else {
		a.release()
		a.release = nil
	}
	return nil
}

func (a *Awake) Close() {
	a.mu.Lock()
	defer a.mu.Unlock()
	a.closed = true
	if a.release != nil {
		a.release()
		a.release = nil
	}
}
