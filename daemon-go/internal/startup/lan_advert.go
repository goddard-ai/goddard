package startup

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

const lanServiceType = "_waku._tcp"

// StartLANAdvert registers a reachable wildcard listener with the platform
// DNS-SD service. The advertisement carries discovery metadata only.
func StartLANAdvert(ctx context.Context, root, name string, addr *net.TCPAddr, protocol uint32, stderr io.Writer) (func(), error) {
	if addr == nil || !addr.IP.IsUnspecified() {
		return func() {}, nil
	}
	id, err := lanInstanceID(filepath.Join(root, "lan-instance-id"))
	if err != nil {
		return nil, err
	}
	program, args, err := lanAdvertCommand(runtime.GOOS, name, id, addr.Port, protocol)
	if err != nil {
		return nil, err
	}
	command := exec.CommandContext(ctx, program, args...)
	command.Stdout, command.Stderr = io.Discard, io.Discard
	if err := command.Start(); err != nil {
		return nil, err
	}
	done := make(chan struct{})
	stopping := make(chan struct{})
	go func() {
		defer close(done)
		if err := command.Wait(); err != nil && ctx.Err() == nil {
			select {
			case <-stopping:
			default:
				fmt.Fprintln(stderr, "LAN advertisement exited")
			}
		}
	}()
	return func() {
		close(stopping)
		_ = command.Process.Signal(os.Interrupt)
		timer := time.NewTimer(time.Second)
		defer timer.Stop()
		select {
		case <-done:
		case <-timer.C:
			_ = command.Process.Kill()
			<-done
		}
	}, nil
}

func lanInstanceID(path string) (string, error) {
	raw, err := os.ReadFile(path)
	if err == nil {
		return wireuuid.Normalize(strings.TrimSpace(string(raw)))
	}
	if !errors.Is(err, os.ErrNotExist) {
		return "", err
	}
	id, err := resourcebroker.NewReservationID()
	if err != nil {
		return "", err
	}
	if err := os.WriteFile(path, []byte(id+"\n"), 0600); err != nil {
		return "", err
	}
	return id, nil
}

func lanAdvertCommand(platform, name, id string, port int, protocol uint32) (string, []string, error) {
	name = strings.TrimSpace(name)
	if name == "" {
		name = "Goddard"
	}
	// DNS-SD instance labels have a 63-byte DNS label limit.
	for len(name) > 63 {
		runes := []rune(name)
		name = string(runes[:len(runes)-1])
	}
	portText := strconv.Itoa(port)
	txt := []string{"v=1", "pv=" + strconv.FormatUint(uint64(protocol), 10), "id=" + id, "name=" + name}
	switch platform {
	case "darwin":
		return "/usr/bin/dns-sd", append([]string{"-R", name, lanServiceType, "local.", portText}, txt...), nil
	case "linux":
		program, err := exec.LookPath("avahi-publish-service")
		if err != nil {
			return "", nil, err
		}
		return program, append([]string{"--", name, lanServiceType, portText}, txt...), nil
	default:
		return "", nil, errors.New("LAN advertisement is unavailable on this platform")
	}
}
