//go:build darwin && arm64 && cgo && whistle_native

package whistle

/*
#cgo LDFLAGS: -lneedle -lc++
#include <stdint.h>
#include <stdlib.h>
int32_t needle_load(const uint8_t*, uint64_t);
const char* needle_last_error(void);
int32_t needle_transcribe(const float*, int32_t, const char*, const char*, int32_t, char*, int32_t);
*/
import "C"

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"sync"
	"unsafe"
)

// Needle owns one process-wide engine and last-error buffer.
var engine struct {
	sync.Mutex
	loaded bool
}

const nativeAvailable = true

func nativeError() string {
	if msg := C.needle_last_error(); msg != nil {
		return C.GoString(msg)
	}
	return "unknown native error"
}

func (m *Model) Transcribe(pcm []int16, language, keywords string) (Result, error) {
	if len(pcm) == 0 || len(pcm) > 16000*30 {
		return Result{}, errors.New("Whistle audio must be between 1 sample and 30 seconds")
	}
	weights, valid := m.read(false)
	if !valid {
		return Result{}, errors.New("Whistle model is not downloaded yet")
	}
	engine.Lock()
	defer engine.Unlock()
	if !engine.loaded {
		// Needle copies the verified weights before returning.
		if C.needle_load((*C.uint8_t)(unsafe.Pointer(&weights[0])), C.uint64_t(len(weights))) != 0 {
			return Result{}, fmt.Errorf("loading Whistle model: %s", nativeError())
		}
		engine.loaded = true
	}
	samples := make([]float32, len(pcm))
	for i, n := range pcm {
		samples[i] = float32(n) / 32768
	}
	var lang, terms *C.char
	switch language {
	case "en", "de", "fr", "es", "it", "nl", "pl":
		lang = C.CString(language)
		defer C.free(unsafe.Pointer(lang))
	}
	if strings.TrimSpace(keywords) != "" {
		terms = C.CString(strings.ReplaceAll(keywords, "\x00", ""))
		defer C.free(unsafe.Pointer(terms))
	}
	output := make([]byte, 1<<20)
	if C.needle_transcribe((*C.float)(unsafe.Pointer(&samples[0])), C.int32_t(len(samples)), lang, terms, 1, (*C.char)(unsafe.Pointer(&output[0])), C.int32_t(len(output))) < 0 {
		return Result{}, fmt.Errorf("Whistle transcription failed: %s", nativeError())
	}
	result := Result{Words: []Word{}}
	n := bytes.IndexByte(output, 0)
	if n < 0 || json.Unmarshal(output[:n], &result) != nil || result.Words == nil {
		return Result{}, errors.New("decoding Whistle result")
	}
	return result, nil
}
