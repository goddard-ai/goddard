package boss

import (
	"encoding/json"
	"errors"
)

type SummonAdmissionSnapshot struct {
	Employee      json.RawMessage
	QueuePosition *uint64
}

// ReadSummonAdmission returns the lifecycle and queue position from one Boss
// snapshot, including retired employees for idempotent summon replies.
func ReadSummonAdmission(raw json.RawMessage, session string) (SummonAdmissionSnapshot, error) {
	state, err := continuityObject(raw)
	if err != nil {
		return SummonAdmissionSnapshot{}, err
	}
	for _, group := range []string{"employees", "retiredEmployees"} {
		rows, err := continuityArray(state, group)
		if err != nil {
			return SummonAdmissionSnapshot{}, err
		}
		for _, row := range rows {
			employee, err := continuityObject(row)
			if err != nil {
				return SummonAdmissionSnapshot{}, err
			}
			id, err := continuityUUID(employee, "sessionId")
			if err != nil {
				return SummonAdmissionSnapshot{}, err
			}
			if id != session {
				continue
			}
			position, err := employeeQueuePosition(raw, session)
			return SummonAdmissionSnapshot{Employee: row, QueuePosition: position}, err
		}
	}
	return SummonAdmissionSnapshot{}, errors.New("Boss summon employee is unavailable")
}
