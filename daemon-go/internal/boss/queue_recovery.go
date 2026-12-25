package boss

import (
	"crypto/sha256"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// DispatchRecoveryIdentity identifies the ticket that a persisted provider
// receipt must match before a dispatch can be confirmed after an interruption.
func DispatchRecoveryIdentity(raw json.RawMessage, session string) (*storage.BossDispatchIdentity, error) {
	id, err := wireuuid.Normalize(session)
	if err != nil {
		return nil, err
	}
	state, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	employees, err := continuityArray(state, "employees")
	if err != nil {
		return nil, err
	}
	for _, raw := range employees {
		employee, err := continuityObject(raw)
		if err != nil {
			return nil, err
		}
		candidate, err := continuityUUID(employee, "sessionId")
		if err != nil {
			return nil, err
		}
		if candidate != id {
			continue
		}
		lifecycle, err := planStringDefault(employee, "state", "working")
		if err != nil || lifecycle != "dispatching" {
			return nil, err
		}
		expired, err := bossEmployeeExpired(employee)
		if err != nil {
			return nil, err
		}
		cancelled, err := bossBoolDefault(employee, "cancelled")
		if err != nil {
			return nil, err
		}
		if expired || cancelled {
			return nil, errors.New("Boss dispatch was cancelled or expired during recovery")
		}
		return ticketDispatchIdentity(employee["ticket"])
	}
	return nil, nil
}

func ticketDispatchIdentity(raw json.RawMessage) (*storage.BossDispatchIdentity, error) {
	ticket, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	generation, err := continuityRequired[uint64](ticket, "generation")
	if err != nil {
		return nil, err
	}
	reservation, err := continuityUUID(ticket, "reservation")
	if err != nil {
		return nil, err
	}
	return &storage.BossDispatchIdentity{Generation: generation, TicketDigest: sha256.Sum256(raw), Reservation: reservation}, nil
}

// VerifyDispatchRecoveryTicket checks the ticket again in the transaction
// where Boss records the recovered launch.
func VerifyDispatchRecoveryTicket(raw json.RawMessage, expected storage.BossDispatchIdentity) error {
	employee, err := continuityObject(raw)
	if err != nil {
		return err
	}
	actual, err := ticketDispatchIdentity(employee["ticket"])
	if err != nil {
		return err
	}
	if *actual != expected {
		return errors.New("Boss ticket changed before recovery confirmation")
	}
	expired, err := bossEmployeeExpired(employee)
	if err != nil {
		return err
	}
	cancelled, err := bossBoolDefault(employee, "cancelled")
	if err != nil {
		return err
	}
	if expired || cancelled {
		return errors.New("Boss dispatch was cancelled or expired during recovery")
	}
	return nil
}
