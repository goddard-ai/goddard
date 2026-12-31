package providers

import (
	"bufio"
	"errors"
	"fmt"
	"io"
	"strconv"
	"strings"
)

func ReadCopilotFrame(reader *bufio.Reader) ([]byte, error) {
	length := -1
	headerBytes := 0
	for {
		raw, err := reader.ReadSlice('\n')
		headerBytes += len(raw)
		if err != nil {
			return nil, err
		}
		if headerBytes > 8192 {
			return nil, errors.New("oversized Copilot header")
		}
		line := strings.TrimSpace(string(raw))
		if line == "" {
			break
		}
		if value, ok := strings.CutPrefix(line, "Content-Length: "); ok {
			n, err := strconv.Atoi(strings.TrimSpace(value))
			if length != -1 || err != nil || n < 0 || n > 4*1024*1024 {
				return nil, errors.New("invalid Copilot frame length")
			}
			length = n
		}
	}
	if length < 0 {
		return nil, errors.New("missing Copilot frame length")
	}
	raw := make([]byte, length)
	_, err := io.ReadFull(reader, raw)
	return raw, err
}

func CopilotFrame(body []byte) []byte {
	return append([]byte(fmt.Sprintf("Content-Length: %d\r\n\r\n", len(body))), body...)
}
