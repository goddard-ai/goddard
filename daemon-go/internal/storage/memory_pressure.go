package storage

import (
	"context"
	"strconv"
	"strings"
	"time"
)

// WatchPressure samples away from request handling. A missing observation
// clears the emergency hold, as in waku_base::pressure and the Rust guard.
func (m *MemoryRecovery) WatchPressure(ctx context.Context) {
	m.critical.Store(hostMemoryCritical())
	go func() {
		ticker := time.NewTicker(5 * time.Second)
		defer ticker.Stop()
		for {
			select {
			case <-ctx.Done():
				return
			case <-ticker.C:
				m.critical.Store(hostMemoryCritical())
			}
		}
	}()
}

func macMemoryCritical(usable int32) bool { return usable < 15 }

func linuxMemoryCritical(psi string) bool {
	for _, line := range strings.Split(psi, "\n") {
		if !strings.HasPrefix(line, "some ") {
			continue
		}
		for _, field := range strings.Fields(line) {
			if value, ok := strings.CutPrefix(field, "avg10="); ok {
				stalls, err := strconv.ParseFloat(value, 64)
				return err == nil && stalls >= 50
			}
		}
		break
	}
	return false
}
