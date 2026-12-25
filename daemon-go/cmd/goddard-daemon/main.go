// Command goddard-daemon is the Go daemon candidate under development.
package main

import (
	"context"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"math"
	"net"
	"net/http"
	"os"
	"os/signal"
	"strings"
	"syscall"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
	"github.com/goddard-ai/goddard/daemon-go/internal/startup"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func main() {
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	if err := run(ctx, os.Args[1:], os.Stdout, os.Stderr); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}

func run(ctx context.Context, args []string, stdout, stderr io.Writer) error {
	flags := flag.NewFlagSet("goddard-daemon", flag.ContinueOnError)
	flags.SetOutput(stderr)
	bind := flags.String("bind", "127.0.0.1:0", "daemon listen address")
	allowRemote := flags.Bool("allow-non-loopback", false, "allow a non-loopback listen address")
	parentPID := flags.Uint("parent-pid", 0, "exit after the supervising process exits")
	origins := make(map[string]struct{})
	flags.Func("allow-origin", "allow an exact browser origin", func(origin string) error {
		if strings.TrimSpace(origin) == "" {
			return errors.New("--allow-origin requires an origin")
		}
		origins[origin] = struct{}{}
		return nil
	})
	if err := flags.Parse(args); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return nil
		}
		return err
	}
	if flags.NArg() != 0 {
		return fmt.Errorf("unknown argument %q", flags.Arg(0))
	}
	var parentSet bool
	flags.Visit(func(f *flag.Flag) { parentSet = parentSet || f.Name == "parent-pid" })
	if parentSet && (*parentPID == 0 || *parentPID > math.MaxInt32 || !startup.ParentMonitoringSupported()) {
		return errors.New("--parent-pid requires a supported positive process id")
	}
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	if parentSet {
		go startup.WatchParent(ctx, uint32(*parentPID), cancel)
	}
	token := os.Getenv("GODDARD_DAEMON_TOKEN")
	if token == "" {
		return errors.New("Goddard daemon authentication token is missing")
	}
	for _, name := range []string{"GODDARD_DAEMON_TOKEN", "GODDARD_AGENT_TOKEN", "GODDARD_TASK_ID", "GODDARD_DAEMON_ADDRESS"} {
		if err := os.Unsetenv(name); err != nil {
			return err
		}
	}
	listener, err := net.Listen("tcp", *bind)
	if err != nil {
		return err
	}
	defer listener.Close()
	if addr := listener.Addr().(*net.TCPAddr); !addr.IP.IsLoopback() && !*allowRemote {
		return fmt.Errorf("refusing non-loopback daemon bind %s; pass --allow-non-loopback only after configuring authentication and exact browser origins", addr)
	}
	state, err := startup.OpenState(ctx, "", nil, func(format string, args ...any) {
		fmt.Fprintf(stderr, format+"\n", args...)
	})
	if err != nil {
		return err
	}
	defer state.Close()
	hub, err := transport.NewHub()
	if err != nil {
		return err
	}
	cwd, err := os.Getwd()
	if err != nil {
		return err
	}
	bossCatalog := func(ctx context.Context) (backend.BossCatalogView, error) {
		return backend.ReadBossCatalog(ctx, state.DB)
	}
	source := &backend.LiveCatalogSource{Sessions: state.Live, DefaultCWD: cwd, Boss: bossCatalog}
	reads, _ := backend.SessionReads(state.DB, state.Live, bossCatalog)
	catalog := &backend.CatalogBackend{Snapshot: source.Snapshot, Fallback: reads}
	dispatch := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: catalog}
	connection := &transport.ExperimentalConnection{Dispatcher: dispatch, Runtime: transport.NewRuntimeQueues(dispatch)}
	handler := &transport.Server{
		ProtocolVersion: transport.CurrentProtocolVersion, PrimaryToken: token,
		AllowedOrigins: origins, Handle: connection.Handle,
		Pair: func(context.Context, string) transport.PairDecision {
			return transport.PairDecision{DeclineMessage: "daemon pairing is unavailable"}
		},
	}
	server := &http.Server{Handler: handler, BaseContext: func(net.Listener) context.Context { return ctx }}
	ready := transport.DaemonReady{
		Address: listener.Addr().String(), ProtocolVersion: transport.CurrentProtocolVersion, PID: os.Getpid(),
	}
	if err := json.NewEncoder(stdout).Encode(ready); err != nil {
		return err
	}
	stop := context.AfterFunc(ctx, func() { _ = server.Close() })
	defer stop()
	if err := server.Serve(listener); !errors.Is(err, http.ErrServerClosed) {
		return err
	}
	return nil
}
