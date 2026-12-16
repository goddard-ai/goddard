package resourcebroker

import (
	"encoding/json"
	"errors"
	"os"
	"reflect"
	"strings"
	"testing"
	"time"
)

func TestAndroidInventoryCompatibility(t *testing.T) {
	var cases []struct {
		Name, Input string
		Expected    []string
	}
	data, err := os.ReadFile("testdata/android_processes.json")
	if err != nil {
		t.Fatal(err)
	}
	if err = json.Unmarshal(data, &cases); err != nil {
		t.Fatal(err)
	}
	for _, c := range cases {
		t.Run(c.Name, func(t *testing.T) {
			got := androidDevices(c.Input)
			if len(got) != len(c.Expected) || (len(got) != 0 && !reflect.DeepEqual(got, c.Expected)) {
				t.Fatalf("got %v, want %v", got, c.Expected)
			}
		})
	}
}

func TestObservationClassFailuresAndDeduplication(t *testing.T) {
	run := func(program string, args ...string) ([]byte, error) {
		switch program {
		case "/usr/bin/xcrun":
			return []byte(`{"devices":{"runtime":[{"state":"Booted","udid":"ABC"},{"state":"Shutdown","udid":"OFF"},{"State":"Booted","udid":"NO"},{"state":"Booted","udid":"ABC"}]}}`), nil
		case "/bin/ps":
			return []byte("emulator -avd test\nemulator -avd test\n"), nil
		default:
			t.Fatalf("unexpected probe: %s", program)
			return nil, nil
		}
	}
	obs := observeDevices(true, true, run)
	if !reflect.DeepEqual(obs.Devices, []string{"android:test", "ios:ABC"}) || len(obs.Blind) != 0 {
		t.Fatalf("observation: %+v", obs)
	}
	failed := observeDevices(true, true, func(program string, _ ...string) ([]byte, error) {
		if program == "/usr/bin/xcrun" {
			return []byte(`{"devices":null}`), nil
		}
		return nil, errors.New("failed")
	})
	if !reflect.DeepEqual(failed.Blind, []string{"ios:", "android:"}) || !reflect.DeepEqual(failed.Errors, []string{"iOS device inventory unavailable", "Android process inventory unavailable; resident acquisitions blocked"}) {
		t.Fatalf("failure: %+v", failed)
	}
	invalid := observeDevices(true, true, func(program string, _ ...string) ([]byte, error) {
		if program == "/usr/bin/xcrun" {
			return []byte("broken"), nil
		}
		return nil, nil
	})
	if !reflect.DeepEqual(invalid.Blind, []string{"ios:"}) || invalid.Errors[0] != "iOS device inventory unavailable; resident acquisitions blocked" {
		t.Fatalf("invalid probe: %+v", invalid)
	}
}

func TestObservationCacheDoesNotBlockReadyReaders(t *testing.T) {
	var cache observationCache
	entered, release := make(chan struct{}), make(chan struct{})
	done := make(chan observation, 1)
	go func() {
		done <- cache.cached(func() observation { close(entered); <-release; return observation{Devices: []string{"ios:A"}} })
	}()
	<-entered
	if got := cache.ready(); !reflect.DeepEqual(got.Blind, []string{"ios:", "android:"}) {
		t.Fatalf("in-progress probe: %+v", got)
	}
	close(release)
	value := <-done
	value.Devices[0] = "changed"
	got := cache.cached(func() observation { t.Error("unexpected second probe"); return observation{} })
	if !reflect.DeepEqual(got.Devices, []string{"ios:A"}) {
		t.Fatalf("cache was modified: %+v", got)
	}
	cache.mu.Lock()
	cache.at = time.Now().Add(-observationTTL)
	cache.mu.Unlock()
	if got = cache.ready(); !reflect.DeepEqual(got.Blind, []string{"ios:", "android:"}) {
		t.Fatalf("expired probe: %+v", got)
	}
}

func TestProbeBoundsOutputAndReportsErrors(t *testing.T) {
	var out boundedOutput
	input := strings.Repeat("x", probeLimit+100)
	if n, err := out.Write([]byte(input)); err != nil || n != len(input) || out.Len() != probeLimit {
		t.Fatal("probe output was not bounded")
	}
	if _, err := probe("/bin/sh", "-c", "exit 7"); err == nil {
		t.Fatal("failed probe was accepted")
	}
}
