package transport

import "fmt"

// ReplayCursor identifies the last event a client received from one runtime.
type ReplayCursor struct {
	SessionID string `json:"sessionId"`
	RuntimeID string `json:"runtimeId"`
	Epoch     string `json:"epoch"`
	Sequence  uint64 `json:"sequence"`
}

// Hello is a validated and decoded hello message. Wire decoding must validate
// the required fields and UUIDs before passing it to AdmitHello.
type Hello struct {
	ProtocolVersion uint32
	Token           string
	ClientID        string
	ResumeFrom      []ReplayCursor
	// Opts into transcript invalidations and replayGap controls. A replayGap
	// requires ordered resynchronization of every resident task view.
	HistoricalTranscriptInvalidation bool
}

// CredentialLookup resolves credentials owned by other daemon services.
// An agent token identifies the task whose restricted command surface it uses.
type CredentialLookup interface {
	Paired(token string) bool
	AgentTask(token string) (taskID string, ok bool)
}

// Admission grants a connection its credential scope and replay rights.
// AgentTask is empty for primary and paired clients. Agent credentials may
// request command responses but must never receive replay or broadcast events.
type Admission struct {
	Primary                          bool
	AgentTask                        string
	ResumeFrom                       []ReplayCursor
	HistoricalTranscriptInvalidation bool
}

// ReceivesEvents reports whether this admitted connection joins the event hub.
func (a Admission) ReceivesEvents() bool { return a.AgentTask == "" }

// HelloRejection is the exact message carried by a rejected wire response.
type HelloRejection struct{ Message string }

// AdmitHello applies version and credential checks in Rust server order.
// It retains no credential in the result. Implementations of CredentialLookup
// must return a non-empty task ID when AgentTask reports success.
func AdmitHello(hello Hello, protocolVersion uint32, primaryToken string, lookup CredentialLookup) (Admission, *HelloRejection) {
	if hello.ProtocolVersion != protocolVersion {
		return Admission{}, &HelloRejection{fmt.Sprintf("client protocol %d does not match daemon protocol %d; press b + enter in the dev watcher, or quit the foreign daemon and relaunch Goddard", hello.ProtocolVersion, protocolVersion)}
	}
	if TokenMatches(primaryToken, hello.Token) {
		return Admission{Primary: true, ResumeFrom: hello.ResumeFrom, HistoricalTranscriptInvalidation: hello.HistoricalTranscriptInvalidation}, nil
	}
	if lookup != nil && lookup.Paired(hello.Token) {
		return Admission{ResumeFrom: hello.ResumeFrom, HistoricalTranscriptInvalidation: hello.HistoricalTranscriptInvalidation}, nil
	}
	if lookup != nil {
		if task, ok := lookup.AgentTask(hello.Token); ok && task != "" {
			return Admission{AgentTask: task}, nil
		}
	}
	return Admission{}, &HelloRejection{"authentication failed"}
}
