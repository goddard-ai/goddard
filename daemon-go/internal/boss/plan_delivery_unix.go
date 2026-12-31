//go:build darwin || linux

package boss

import (
	"bytes"
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
	"golang.org/x/sys/unix"
)

// These names match the Rust receipt on disk, including the different casing
// used by the embedded protocol revision.
type planReceipt struct {
	Assignment   string          `json:"assignment"`
	Project      string          `json:"execution_project"`
	Workspace    string          `json:"execution_workspace"`
	Grants       json.RawMessage `json:"grants"`
	Attempt      string          `json:"attempt"`
	Runtime      string          `json:"runtime_generation"`
	Revision     json.RawMessage `json:"revision"`
	Artifact     string          `json:"artifact"`
	Sections     []string        `json:"section_digests"`
	Mode         string          `json:"delivery_mode"`
	Phase        string          `json:"phase"`
	Failure      *string         `json:"failure"`
	Acknowledged bool            `json:"acknowledged"`
	Delivered    bool            `json:"delivered"`
}

type planRecord struct {
	Receipt  planReceipt       `json:"receipt"`
	Withheld []json.RawMessage `json:"withheld"`
}

type deliveryReadiness struct {
	Binding      PlanBinding       `json:"binding"`
	Attempt      string            `json:"attempt"`
	Runtime      string            `json:"runtimeGeneration"`
	Phase        string            `json:"phase"`
	Delivered    bool              `json:"delivered"`
	Acknowledged bool              `json:"acknowledged"`
	Failure      *PlanBindingError `json:"failure"`
}

func (d *PlanDelivery) deliveredReadiness() deliveryReadiness {
	r := d.record.Receipt
	return deliveryReadiness{Binding: d.binding, Attempt: r.Attempt, Runtime: r.Runtime, Phase: "delivered", Delivered: true}
}

type PlanDelivery struct {
	readiness json.RawMessage
	root      string
	binding   PlanBinding
	content   string
	approved  uint64
	record    planRecord
}

const deliveryInstruction = "Required-plan delivery is confirmed by the adapter accepting the complete approved text and assignment. No employee acknowledgement command or acknowledgement line is required or supported; acknowledged=false is a historical field and does not block a delivered attempt. An artifact digest alone is not delivery evidence. Preserve the approved binding and all assignment restrictions; report conflicting instructions to your supervisor rather than fabricating acknowledgement."

func (d *PlanDelivery) prefix(followup bool) string {
	r := d.record.Receipt
	header := fmt.Sprintf("If required-plan access or CLI blocker reporting fails, report through this owned runtime by emitting a standalone line: PLAN-BLOCKER %s %s runtimeAuthentication (or runtimeUnavailable, artifactInaccessible, integrity, accessDenied). Never include secrets or private paths. This controller records and retries supervisor delivery independently of the CLI bearer.\n%s\n", r.Attempt, r.Runtime, deliveryInstruction)
	if followup {
		return header + fmt.Sprintf("Approved plan reread artifact: %s (revision %s, SHA-256 %s).\n\n", r.Artifact, d.binding.RevisionID, d.binding.ContentDigest)
	}
	return header + fmt.Sprintf("Approved plan delivery — the complete approved revision is the authoritative specification for this assignment. Exact-version reread artifact: %s. Execution workspace: %s. Work only in this current assigned workspace; earlier workspace locators are historical.\nOwner: %s; plan: %s; approved revision: %s; approval actor: human; approved at: %d; SHA-256: %s; bytes: %d.\nAssignment: %s; attempt: %s; runtime generation: %s.\n\nComplete approved text (authoritative; identical to the bound artifact):\n%s\n\nImplementation assignment:\n", r.Artifact, r.Workspace, d.binding.OwnerID, d.binding.PlanID, d.binding.RevisionID, d.approved, d.binding.ContentDigest, len(d.content), r.Assignment, r.Attempt, r.Runtime, d.content)
}

func boundDelivery(root string, state, employee planFields) (*PlanDelivery, error) {
	kind, err := planStringDefault(employee, "assignmentKind", "implementation")
	if err != nil {
		return nil, err
	}
	if kind == "research" {
		return nil, nil
	}
	if kind != "implementation" {
		return nil, errors.New("unknown plan assignment kind")
	}
	raw, err := json.Marshal(state)
	if err != nil {
		return nil, err
	}
	entry, err := json.Marshal(employee)
	if err != nil {
		return nil, err
	}
	if err = ValidateEmployeePlanBinding(raw, entry, true); err != nil {
		return nil, err
	}
	if !continuityPresent(employee["planBinding"]) {
		return nil, nil
	}
	var d PlanDelivery
	if err = json.Unmarshal(employee["planBinding"], &d.binding); err != nil {
		return nil, err
	}
	plans, err := continuityArray(state, "planning")
	if err != nil {
		return nil, err
	}
	_, plan, err := findPlan(plans, d.binding.PlanID)
	if err != nil {
		return nil, err
	}
	revisions, err := continuityArray(plan, "approvedRevisions")
	if err != nil {
		return nil, err
	}
	r := &d.record.Receipt
	for _, raw := range revisions {
		var rev struct {
			ID, Content string
			ApprovedAt  uint64
		}
		if err = json.Unmarshal(raw, &rev); err != nil {
			return nil, err
		}
		if rev.ID == d.binding.RevisionID {
			d.content, d.approved, r.Revision = rev.Content, rev.ApprovedAt, raw
			break
		}
	}
	if r.Revision == nil || len(d.content) > maxBossFileBytes {
		return nil, planFailure("deliveryUnsupported", "the complete approved plan exceeds the verified delivery bound or is unavailable")
	}
	r.Assignment, err = continuityUUID(employee, "sessionId")
	if err != nil {
		return nil, err
	}
	d.readiness = employee["planReadiness"]
	r.Grants = employee["permissions"]
	d.root, err = filepath.EvalSymlinks(root)
	if err != nil {
		return nil, err
	}
	return &d, nil
}

func (d *PlanDelivery) artifactDir() string {
	r := d.record.Receipt
	return "agent/" + r.Assignment + "/approved-plans/" + r.Attempt
}

func (d *PlanDelivery) Verify() error {
	if d == nil {
		return nil
	}
	dir, err := bossDirectory(d.root, d.artifactDir(), false)
	if err != nil {
		return planFailure("artifactInaccessible", "approved plan artifact directory is unavailable")
	}
	defer dir.Close()
	data, err := readBossFile(int(dir.Fd()), "approved-plan.md")
	if err != nil {
		return planFailure("artifactInaccessible", "approved plan artifact is unavailable")
	}
	if data != d.content {
		return planFailure("integrity", "artifact differs from the bound approved revision")
	}
	return nil
}

func (d *PlanDelivery) save(create bool) error {
	r := d.record.Receipt
	dir, err := bossDirectory(d.root, "plan-delivery/"+r.Assignment+"/"+r.Attempt, create)
	if err != nil {
		return err
	}
	defer dir.Close()
	data, err := json.Marshal(d.record)
	if err != nil {
		return err
	}
	if len(data) > 4<<20 {
		return errors.New("plan delivery record exceeds supported size")
	}
	if err = publishBossFile(int(dir.Fd()), "delivery.json", string(data), !create); err != nil {
		return err
	}
	return dir.Sync()
}

func loadPlanRecord(dir *os.File, root, task string) (planRecord, error) {
	var rec planRecord
	id, err := readBossFile(int(dir.Fd()), "current-attempt")
	if err != nil {
		return rec, err
	}
	attempt, err := wireuuid.Normalize(strings.TrimSpace(id))
	if err != nil {
		return rec, err
	}
	records, err := bossDirectory(root, "plan-delivery/"+task+"/"+attempt, false)
	if err != nil {
		return rec, errors.New("missing previous plan delivery")
	}
	defer records.Close()
	raw, err := readPrivateText(int(records.Fd()), "delivery.json", 4<<20)
	if err != nil || json.Unmarshal([]byte(raw), &rec) != nil || rec.Receipt.Assignment != task || rec.Receipt.Attempt != attempt || rec.Withheld == nil {
		return rec, errors.New("invalid previous plan delivery")
	}
	return rec, nil
}

func sectionDigests(content string) []string {
	var sections []string
	for start := 0; ; start += 8192 {
		end := min(start+8192, len(content))
		sections = append(sections, fmt.Sprintf("%x", sha256.Sum256([]byte(content[start:end]))))
		if end == len(content) {
			break
		}
	}
	return sections
}

func (d *PlanDelivery) prepare(project, runtime, workspace, brief string) error {
	r := &d.record.Receipt
	var err error
	r.Project, err = wireuuid.Normalize(project)
	if err != nil {
		return err
	}
	r.Runtime, err = wireuuid.Normalize(runtime)
	if err != nil {
		return err
	}
	r.Workspace, err = filepath.EvalSymlinks(workspace)
	if err != nil {
		return err
	}
	dir, err := bossDirectory(d.root, "plan-delivery/"+r.Assignment, true)
	if err != nil {
		return err
	}
	defer dir.Close()
	prior, err := loadPlanRecord(dir, d.root, r.Assignment)
	if err == nil {
		if !prior.Receipt.Delivered || len(prior.Withheld) > 0 || (prior.Receipt.Phase != "delivered" && prior.Receipt.Phase != "blocked") || prior.Receipt.Runtime == r.Runtime {
			return errors.New("previous plan delivery requires reconciliation")
		}
	} else if !errors.Is(err, unix.ENOENT) {
		return err
	}
	r.Attempt, err = wireuuid.New()
	if err != nil {
		return err
	}
	r.Mode, r.Phase = "complete-input-inline", "preparing"
	r.Sections = sectionDigests(d.content)
	pending, err := json.Marshal([]any{brief, []any{}})
	if err != nil {
		return err
	}
	d.record.Withheld = []json.RawMessage{pending}
	r.Artifact = filepath.Join(d.root, d.artifactDir(), "approved-plan.md")
	artifact, err := bossDirectory(d.root, d.artifactDir(), true)
	if err != nil {
		return err
	}
	defer artifact.Close()
	fd := int(artifact.Fd())
	if err = publishPrivateFile(fd, "approved-plan.md", d.content, false, 0400); err != nil {
		return err
	}

	if err = artifact.Sync(); err != nil {
		return err
	}
	if err = d.Verify(); err != nil {
		return err
	}
	if err = d.save(true); err != nil {
		return err
	}
	if err = publishBossFile(int(dir.Fd()), "current-attempt", r.Attempt, true); err != nil {
		return err
	}
	return dir.Sync()
}

func deliveryForTask(root string, raw json.RawMessage, task string) (*PlanDelivery, error) {
	state, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	employee, err := lookupAssignmentEmployee(state, task, false)
	if err != nil || employee == nil {
		return nil, err
	}
	return boundDelivery(root, state, employee)
}

func PrepareImplementation(root string, raw json.RawMessage, task, project, provider string, launch EmployeeLaunch) (string, *PlanDelivery, error) {
	d, err := deliveryForTask(root, raw, task)
	if err != nil || d == nil {
		return "", nil, err
	}
	if provider != "codex" && provider != "devin" {
		return "", nil, planFailure("deliveryUnsupported", "this adapter has no verified complete-input delivery contract")
	}
	if !launch.Provisioned {
		return "", nil, planFailure("runtimeAuthentication", "plan runtime authentication unavailable: scoped agent surface missing")
	}
	if err = d.prepare(project, launch.Runtime, launch.Workspace, launch.Brief); err != nil {
		return "", nil, err
	}
	return d.prefix(false), d, nil
}

// Never trust a path or an approved revision supplied by the on-disk receipt.
// Derive the artifact location from the task and attempt, and check the
// stored revision against the committed roster before using its bytes.
func (d *PlanDelivery) restore() error {
	expected := d.record.Receipt
	dir, err := bossDirectory(d.root, "plan-delivery/"+expected.Assignment, false)
	if err != nil {
		return err
	}
	defer dir.Close()
	d.record, err = loadPlanRecord(dir, d.root, expected.Assignment)
	if err != nil {
		return err
	}
	r := d.record.Receipt
	same := func(a, b json.RawMessage) bool {
		decode := func(raw json.RawMessage, out *any) error {
			dec := json.NewDecoder(bytes.NewReader(raw))
			dec.UseNumber()
			return dec.Decode(out)
		}
		var x, y any
		return decode(a, &x) == nil && decode(b, &y) == nil && reflect.DeepEqual(x, y)
	}
	if !reflect.DeepEqual(r.Sections, sectionDigests(d.content)) || !same(r.Grants, expected.Grants) || !same(r.Revision, expected.Revision) || r.Artifact != filepath.Join(d.root, d.artifactDir(), "approved-plan.md") || r.Mode != "complete-input-inline" || r.Failure != nil {
		return planFailure("integrity", "plan delivery record no longer matches the approved assignment")
	}
	return d.Verify()
}

// During prompt persistence the session update temporarily dirties the route.
// Its owner pins the runtime under the route lock. Confirmation instead reads
// the recertified active route after that write commits.
func (d *PlanDelivery) CheckRoute(ctx context.Context, conn *sql.Conn, runtime string) error {
	if d == nil {
		return nil
	}
	r := d.record.Receipt
	var err error
	if runtime == "" {
		runtime, err = storage.LoadActiveDaemonRouteInTransaction(ctx, conn, r.Assignment)
	}
	if err != nil {
		return err
	}
	if runtime != r.Runtime {
		return planFailure("runtimeUnavailable", "plan runtime changed before delivery")
	}
	var project string
	if err = conn.QueryRowContext(ctx, "SELECT project_id FROM sessions WHERE id=? AND boss_managed=1 AND archived_at IS NULL", r.Assignment).Scan(&project); err != nil {
		return err
	}
	if r.Project != project {
		return planFailure("conflict", "plan execution project changed")
	}
	return d.Verify()
}

// Called only after the acceptance verifier has checked the provider receipt
// and live ticket, including on recovery of an interrupted confirmation.
func (l *PromptAuthorityLease) confirmPlanDelivery(ctx context.Context, conn *sql.Conn, state, employee planFields) error {
	d, err := boundDelivery(l.owner.Root(), state, employee)
	if err != nil || d == nil {
		return err
	}
	if err = d.restore(); err != nil {
		return err
	}
	r := &d.record.Receipt
	if err = d.CheckRoute(ctx, conn, ""); err != nil {
		return err
	}
	ticket, err := ticketDispatchIdentity(employee["ticket"])
	if err != nil {
		return err
	}
	intent, err := storage.FindBossDispatchSubmission(ctx, conn, r.Assignment, *ticket)
	if err != nil {
		return err
	}
	if intent == nil || intent.Receipt == nil || !strings.HasPrefix(intent.Submission.Input, d.prefix(false)) {
		return planFailure("integrity", "accepted submission lacks the exact approved input")
	}
	if r.Phase == "preparing" && !r.Delivered {
		var brief string
		if err = conn.QueryRowContext(ctx, "SELECT content FROM messages WHERE session_id=? AND id=? AND role='user'", r.Assignment, intent.Submission.MessageID).Scan(&brief); err != nil {
			return err
		}
		var pending []json.RawMessage
		var assigned string
		if len(d.record.Withheld) != 1 || json.Unmarshal(d.record.Withheld[0], &pending) != nil || len(pending) != 2 || json.Unmarshal(pending[0], &assigned) != nil || assigned != brief || string(pending[1]) != "[]" {
			return planFailure("integrity", "withheld prompt differs from the submitted assignment")
		}
		if brief == "" || !strings.HasSuffix(intent.Submission.Input, brief) {
			return planFailure("integrity", "accepted submission lacks the assigned brief")
		}
		r.Delivered = true
		r.Phase = "delivered"
		d.record.Withheld = []json.RawMessage{}
		if err = d.save(false); err != nil {
			return err
		}
	}
	if !r.Delivered || r.Phase != "delivered" || len(d.record.Withheld) != 0 {
		return planFailure("deliveryUnsupported", "plan delivery requires reconciliation")
	}
	employee["planReadiness"], err = json.Marshal(d.deliveredReadiness())
	return err
}

func ImplementationFollowup(root string, raw json.RawMessage, task string) (string, *PlanDelivery, error) {
	d, err := deliveryForTask(root, raw, task)
	if err != nil || d == nil {
		return "", nil, err
	}
	var ready deliveryReadiness
	if json.Unmarshal(d.readiness, &ready) != nil || ready.Phase != "delivered" || !ready.Delivered {
		return "", nil, storage.ErrAgentQueueRetry
	}
	if err = d.restore(); err != nil {
		return "", nil, err
	}
	r := d.record.Receipt
	if r.Phase != "delivered" || !r.Delivered || len(d.record.Withheld) != 0 {
		return "", nil, storage.ErrAgentQueueRetry
	}
	if ready != d.deliveredReadiness() {
		return "", nil, storage.ErrAgentQueueRetry
	}
	return d.prefix(true), d, nil
}
