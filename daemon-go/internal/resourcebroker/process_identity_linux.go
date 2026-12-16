//go:build linux

package resourcebroker

import (
	"os"
	"strconv"
	"strings"
)

func processStartTime(pid uint32) (uint64, bool) {
	data, err := os.ReadFile("/proc/" + strconv.FormatUint(uint64(pid), 10) + "/stat")
	if err != nil {
		return 0, false
	}
	end := strings.LastIndexByte(string(data), ')')
	if end < 0 || end+2 > len(data) {
		return 0, false
	}
	fields := strings.Fields(string(data[end+2:]))
	if len(fields) <= 19 {
		return 0, false
	}
	value, err := strconv.ParseUint(fields[19], 10, 64)
	return value, err == nil
}
