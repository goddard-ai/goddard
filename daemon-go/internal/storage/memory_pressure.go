package storage

import (
	"context"
	"strconv"
	"strings"
	"time"
)

type memoryLevel uint8

const (
	normalMemory memoryLevel = iota
	elevatedMemory
	criticalMemory
)

// WatchPressure samples away from request handling. A missing observation
// clears the emergency hold, as in waku_base::pressure and the Rust guard.
func (m *MemoryRecovery) WatchPressure(ctx context.Context) <-chan struct{} {
	// Drop samples during teardown so stale pressure cannot evict a second runtime.
	pressure := make(chan struct{})
	m.critical.Store(hostMemoryLevel() == criticalMemory)
	go func() {
		ticker := time.NewTicker(5 * time.Second)
		defer ticker.Stop()
		for {
			select {
			case <-ctx.Done():
				return
			case <-ticker.C:
				level := hostMemoryLevel()
				m.critical.Store(level == criticalMemory)
				if level >= elevatedMemory {
					select {
					case pressure <- struct{}{}:
					default:
					}
				}
			}
		}
	}()
	return pressure
}

func macMemoryLevel(usable int32) memoryLevel {
	switch {
	case usable < 15:
		return criticalMemory
	case usable < 25:
		return elevatedMemory
	default:
		return normalMemory
	}
}

func linuxMemoryLevel(psi string) memoryLevel {
	for _, line := range strings.Split(psi, "\n") {
		if !strings.HasPrefix(line, "some ") {
			continue
		}
		for _, field := range strings.Fields(line) {
			if value, ok := strings.CutPrefix(field, "avg10="); ok {
				stalls, err := strconv.ParseFloat(value, 64)
				switch {
				case err != nil:
					return normalMemory
				case stalls >= 50:
					return criticalMemory
				case stalls > 20:
					return elevatedMemory
				default:
					return normalMemory
				}
			}
		}
		break
	}
	return normalMemory
}
