//go:build darwin || linux

package resourcebroker

import (
	"bytes"
	"encoding/json"
	"reflect"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type admissionOwner struct {
	Daemon        string `json:"daemon"`
	Provider      string `json:"provider"`
	Model         string `json:"model"`
	LiveLimit     uint32 `json:"live_limit"`
	HardCap       uint32 `json:"hard_cap"`
	AllowBurst    bool   `json:"allow_burst"`
	SkipWaitOrder bool   `json:"skip_wait_order"`
}
type deviceOwner struct {
	ID              string          `json:"id"`
	Task            string          `json:"task"`
	Purpose         string          `json:"purpose"`
	Resources       resourceSet     `json:"resources"`
	HolderPID       uint32          `json:"holder_pid"`
	DaemonPID       uint32          `json:"daemon_pid"`
	TurnID          *string         `json:"turn_id"`
	OwnerPID        *uint32         `json:"owner_pid"`
	WorkloadPID     *uint32         `json:"workload_pid"`
	WorkloadStarted *uint64         `json:"workload_started"`
	ReapSignalledAt *uint64         `json:"reap_signalled_at"`
	RequestedAt     uint64          `json:"requested_at"`
	Deadline        uint64          `json:"deadline"`
	GrantedAt       *uint64         `json:"granted_at"`
	Cancelled       bool            `json:"cancelled"`
	Released        bool            `json:"released"`
	Admission       *admissionOwner `json:"admission"`
}

// deviceOwners compares the typed fields Rust uses, ignoring its transient
// duration and waiting diagnostics as well as fields unknown to Rust.
func (l *lockedLedger) deviceOwners() ([]deviceOwner, error) {
	var rows []json.RawMessage
	if err := json.Unmarshal(l.fields["reservations"], &rows); err != nil {
		return nil, err
	}
	var owners []deviceOwner
	for _, raw := range rows {
		fields, err := object(raw, reservationSchema, false)
		if err != nil {
			return nil, err
		}
		for key := range fields {
			if _, ok := reservationSchema[key]; !ok {
				delete(fields, key)
			}
		}
		if admission, ok := fields["admission"]; ok && !bytes.Equal(bytes.TrimSpace(admission), []byte("null")) {
			claim, err := object(admission, admissionSchema, false)
			if err != nil {
				return nil, err
			}
			for key := range claim {
				if _, ok := admissionSchema[key]; !ok {
					delete(claim, key)
				}
			}
			fields["admission"], err = json.Marshal(claim)
			if err != nil {
				return nil, err
			}
		}
		data, err := json.Marshal(fields)
		if err != nil {
			return nil, err
		}
		var row deviceOwner
		if err = json.Unmarshal(data, &row); err != nil {
			return nil, err
		}
		if row.GrantedAt == nil {
			continue
		}
		found := false
		for _, key := range row.Resources.Exclusive {
			if strings.HasPrefix(key, "ios:") || strings.HasPrefix(key, "android:") {
				found = true
				break
			}
		}
		if !found {
			continue
		}
		row.ID, err = wireuuid.Normalize(row.ID)
		if err != nil {
			return nil, err
		}
		row.Task, err = wireuuid.Normalize(row.Task)
		if err != nil {
			return nil, err
		}
		if row.TurnID != nil {
			value, err := wireuuid.Normalize(*row.TurnID)
			if err != nil {
				return nil, err
			}
			row.TurnID = &value
		}
		if row.Admission != nil {
			row.Admission.Daemon, err = wireuuid.Normalize(row.Admission.Daemon)
			if err != nil {
				return nil, err
			}
		}
		owners = append(owners, row)
	}
	return owners, nil
}

// withFreshInventory serializes fresh probes across daemons but releases the
// authority lock during observation. apply runs with both locks held and must
// commit any ledger change before returning.
func withFreshInventory(root string, observe func() observation, apply func(*lockedLedger, observation) error) error {
	inventory, err := lockFile(root, "inventory.lock")
	if err != nil {
		return err
	}
	defer inventory.Close()
	ledger, err := openLedger(root)
	if err != nil {
		return err
	}
	defer func() {
		if ledger != nil {
			_ = ledger.close()
		}
	}()
	for i := 0; i < 2; i++ {
		owners, err := ledger.deviceOwners()
		if err != nil {
			return err
		}
		if err = ledger.close(); err != nil {
			ledger = nil
			return err
		}
		ledger = nil
		obs := observe()
		ledger, err = openLedger(root)
		if err != nil {
			return err
		}
		after, err := ledger.deviceOwners()
		if err != nil {
			return err
		}
		if reflect.DeepEqual(owners, after) {
			return apply(ledger, obs)
		}
	}
	return apply(ledger, unprobedObservation())
}
