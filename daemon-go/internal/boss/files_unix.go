//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"io"
	"os"
	pathpkg "path"
	"sort"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
	"golang.org/x/sys/unix"
)

const maxBossFileBytes = 256 * 1024

func bossFilePath(name string, list bool) (string, error) {
	if name == "" && list {
		return "", nil
	}
	if name == "" || strings.HasPrefix(name, "/") || strings.ContainsAny(name, "\\:\x00") || name == "." || strings.HasPrefix(name, "./") || strings.Contains("/"+name+"/", "/../") {
		return "", errors.New("Boss paths must be relative and cannot contain traversal")
	}
	name = pathpkg.Clean(name)
	if name == "memory/plans" || strings.HasPrefix(name, "memory/plans/") {
		name = strings.TrimPrefix(name, "memory/")
	}
	return name, nil
}

type fileGrant struct {
	owner   bool
	pins    []string
	persona string
}

func employeeFileGrant(state map[string]json.RawMessage, caller string) (fileGrant, error) {
	var grant fileGrant
	employee, err := lookupAssignmentEmployee(state, caller, false)
	if err != nil {
		return grant, err
	}
	if employee == nil {
		return grant, errors.New("this task is not a Boss employee")
	}
	expired, err := bossEmployeeExpired(employee)
	if err != nil {
		return grant, err
	}
	if expired {
		return grant, errors.New("this employee has expired")
	}
	var personas []struct{ ID string }
	var id string
	if json.Unmarshal(employee["personaId"], &id) == nil && id != "" && json.Unmarshal(state["personas"], &personas) == nil {
		for _, persona := range personas {
			if persona.ID == id {
				grant.persona = "personas/" + id + "/PERSONA.md"
				if pins := employee["pinnedFiles"]; pins != nil && json.Unmarshal(pins, &grant.pins) != nil {
					return fileGrant{}, errors.New("invalid employee file pins")
				}
				break
			}
		}
	}
	return grant, nil
}

func (g fileGrant) allows(name string, dir bool) bool {
	if g.owner || name == "plans" || strings.HasPrefix(name, "plans/") {
		return true
	}
	if g.persona == "" || strings.HasPrefix(strings.ToLower(name), "memory/") {
		return false
	}
	if name == g.persona || (dir && name == "") {
		return true
	}
	for _, pin := range g.pins {
		if strings.HasPrefix(strings.ToLower(pin), "memory/") {
			continue
		}
		if pin == name || strings.HasPrefix(name, pin+"/") || (dir && strings.HasPrefix(pin, name+"/")) {
			return true
		}
	}
	return false
}

func (g *PromptAuthorityGate) FileOperation(ctx context.Context, db *sql.DB, caller, kind, name, content string, fresh func() (json.RawMessage, error)) (any, error) {
	list, write := kind == "listFiles", kind == "writeFile" || kind == "createFolder"
	if !list && !write && kind != "readFile" && kind != "previewPlan" {
		return nil, errors.New("invalid Boss file operation")
	}
	var err error
	if kind != "previewPlan" {
		name, err = bossFilePath(name, list)
	}
	if err != nil {
		return nil, err
	}
	// The approval handoff may still own the roster when the app refreshes
	// its preview. Bound the wait independently of the file operation.
	wait, cancel := context.WithTimeout(ctx, 500*time.Millisecond)
	lease, err := g.observe(wait)
	cancel()
	if errors.Is(err, context.DeadlineExceeded) && ctx.Err() == nil {
		return nil, ErrPromptAuthorityBusy
	}
	if err != nil {
		return nil, err
	}
	defer lease.Close()
	conn, err := db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	defer conn.Close()
	personaRead := !write && (name == "" && list || name == "personas" || strings.HasPrefix(name, "personas/"))
	var result any
	run := func() error {
		current, rev, err := ReadSnapshotInTransaction(ctx, conn)
		if err != nil {
			return err
		}
		expected := &rev
		if len(current) == 0 {
			if caller != "" || fresh == nil {
				return errors.New("Boss state is unavailable")
			}
			current, err = fresh()
			if err != nil {
				return err
			}
			expected = nil
		}
		state, err := continuityObject(current)
		if err != nil {
			return err
		}
		grant := fileGrant{owner: true}
		if caller != "" {
			if ctx.Value(employeeAssignmentKey{}) != nil {
				employee, err := lookupAssignmentEmployee(state, caller, false)
				if err != nil {
					return err
				}
				if err = verifyEmployeeGrant(ctx, employee); err != nil {
					return err
				}
			}
			denied := errors.New("only the boss or a human can change personas and Boss files")
			if err = lease.ensureBossAuthority(ctx, conn, caller, denied); err != nil {
				if write || !errors.Is(err, denied) {
					return err
				}
				grant, err = employeeFileGrant(state, caller)
				if err != nil {
					return err
				}
			}
		}
		if kind == "previewPlan" {
			result, err = grant.previewPlan(g.owner.Root(), state, name)
			return err
		}
		if !grant.allows(name, list) {
			return errors.New("persona does not grant access to this Boss file")
		}
		if kind == "writeFile" {
			if len(content) > maxBossFileBytes {
				return errors.New("Boss file is too large")
			}
			lower := strings.ToLower(name)
			if strings.HasPrefix(lower, "personas/") && strings.HasSuffix(lower, "/persona.md") {
				return errors.New("edit persona Markdown using upsertPersona")
			}
			var plans []struct {
				PlanFile    string
				FinalizedAt *uint64
			}
			if state["planning"] != nil && json.Unmarshal(state["planning"], &plans) != nil {
				return errors.New("invalid Boss plans")
			}
			for _, plan := range plans {
				if plan.FinalizedAt != nil && strings.EqualFold(plan.PlanFile, name) {
					return errors.New("this plan is finalized — its document is frozen")
				}
			}
		}
		if write {
			if _, err = incrementEnqueueCounter(state, "revision"); err != nil {
				return err
			}
			encoded, err := json.Marshal(state)
			if err != nil {
				return err
			}
			if _, err = lease.SaveSnapshotInTransaction(ctx, conn, expected, encoded); err != nil {
				return err
			}
		}
		if personaRead && (expected != nil || list && (name == "" || name == "personas")) {
			if expected == nil {
				if _, err = lease.SaveSnapshotInTransaction(ctx, conn, nil, current); err != nil {
					return err
				}
			}
			if err = grant.ensurePersonaFiles(g.owner.Root(), current); err != nil {
				return err
			}
		}
		result, err = grant.operate(g.owner.Root(), kind, name, content)
		return err
	}
	if write || personaRead && caller == "" {
		err = queueAttemptTransaction(ctx, conn, run)
	} else if _, err = conn.ExecContext(ctx, "BEGIN"); err == nil {
		defer conn.ExecContext(context.WithoutCancel(ctx), "ROLLBACK")
		err = run()
	}
	return result, err
}

// Walk one directory descriptor at a time. A concurrent rename or symlink
// substitution must never redirect an employee read or an atomic replacement.
func bossDirectory(root, dir string, create bool) (*os.File, error) {
	parent, err := os.Open(root)
	if err != nil {
		return nil, err
	}
	for _, part := range strings.Split(dir, "/") {
		fd := int(parent.Fd())
		if create {
			if err = unix.Mkdirat(fd, part, 0700); err != nil && !errors.Is(err, unix.EEXIST) {
				parent.Close()
				return nil, err
			}
		}
		next, err := unix.Openat(fd, part, unix.O_DIRECTORY|unix.O_RDONLY|unix.O_NOFOLLOW|unix.O_CLOEXEC, 0)
		parent.Close()
		if err != nil {
			return nil, err
		}
		parent = os.NewFile(uintptr(next), part)
	}
	return parent, nil
}

func (g fileGrant) operate(root, kind, name, content string) (any, error) {
	dir, base := pathpkg.Split(name)
	if kind == "listFiles" || kind == "createFolder" {
		dir = name
	}
	parent, err := bossDirectory(root, pathpkg.Join("boss/files", dir), kind == "createFolder" || kind == "writeFile" || (kind == "listFiles" && dir == ""))
	if err != nil {
		return nil, err
	}
	defer parent.Close()
	fd := int(parent.Fd())
	switch kind {
	case "listFiles":
		entries, err := parent.Readdirnames(-1)
		if err != nil {
			return nil, err
		}
		type file struct {
			Path      string `json:"path"`
			Directory bool   `json:"directory"`
		}
		files := make([]file, 0, len(entries))
		for _, entry := range entries {
			child := pathpkg.Join(name, entry)
			var info unix.Stat_t
			if err := unix.Fstatat(fd, entry, &info, unix.AT_SYMLINK_NOFOLLOW); err != nil {
				if errors.Is(err, unix.ENOENT) {
					continue
				}
				return nil, err
			}
			dir := info.Mode&unix.S_IFMT == unix.S_IFDIR
			if info.Mode&unix.S_IFMT != unix.S_IFLNK && g.allows(child, dir) {
				files = append(files, file{child, dir})
			}
		}
		sort.Slice(files, func(i, j int) bool {
			if files[i].Directory != files[j].Directory {
				return files[i].Directory
			}
			return files[i].Path < files[j].Path
		})
		return map[string]any{"type": "files", "files": files}, nil
	case "readFile":
		data, err := readBossFile(fd, base)
		if err != nil {
			return nil, err
		}
		return map[string]any{"type": "file", "path": name, "content": data}, nil
	case "writeFile":
		var st unix.Stat_t
		if err = unix.Fstatat(fd, base, &st, unix.AT_SYMLINK_NOFOLLOW); err == nil && st.Mode&unix.S_IFMT != unix.S_IFREG {
			return nil, errors.New("expected a regular Boss file")
		} else if err != nil && !errors.Is(err, unix.ENOENT) {
			return nil, err
		}
		if err := publishBossFile(fd, base, content, true); err != nil {
			return nil, err
		}
	}
	return map[string]any{"type": "saved"}, nil
}

func readBossFile(fd int, base string) (string, error) {
	return readPrivateText(fd, base, maxBossFileBytes)
}

func readPrivateText(fd int, base string, limit int64) (string, error) {
	n, err := unix.Openat(fd, base, unix.O_RDONLY|unix.O_NONBLOCK|unix.O_NOFOLLOW|unix.O_CLOEXEC, 0)
	if err != nil {
		return "", err
	}
	f := os.NewFile(uintptr(n), base)
	defer f.Close()
	info, err := f.Stat()
	if err != nil {
		return "", err
	}
	if !info.Mode().IsRegular() {
		return "", errors.New("expected a regular Boss file")
	}
	data, err := io.ReadAll(io.LimitReader(f, limit+1))
	if err != nil {
		return "", err
	}
	if int64(len(data)) > limit {
		return "", errors.New("Boss file is too large")
	}
	if !utf8.Valid(data) {
		return "", errors.New("invalid UTF-8 in Boss file")
	}

	return string(data), nil
}

func publishBossFile(fd int, base, content string, replace bool) error {
	return publishPrivateFile(fd, base, content, replace, 0600)
}

func publishPrivateFile(fd int, base, content string, replace bool, mode os.FileMode) error {
	tmp, err := wireuuid.New()
	if err != nil {
		return err
	}
	n, err := unix.Openat(fd, tmp, unix.O_WRONLY|unix.O_CREAT|unix.O_EXCL|unix.O_CLOEXEC, 0600)
	if err != nil {
		return err
	}
	f := os.NewFile(uintptr(n), tmp)
	_, err = f.WriteString(content)
	if err == nil {
		err = f.Chmod(mode)
	}
	if err == nil {
		err = f.Sync()
	}
	if closeErr := f.Close(); err == nil {
		err = closeErr
	}
	if err == nil {
		if replace {
			err = unix.Renameat(fd, tmp, fd, base)
		} else {
			err = unix.Linkat(fd, tmp, fd, base, 0)
			if err == nil {
				return unix.Unlinkat(fd, tmp, 0)
			}
		}
	}
	if err != nil {
		unix.Unlinkat(fd, tmp, 0)
		return err
	}
	return nil
}

// EnsurePersonaFiles publishes missing roster Markdown without replacing local
// files on restart. Link the synced temporary file only if the name is free.
func EnsurePersonaFiles(root string, raw json.RawMessage) error {
	return (fileGrant{owner: true}).ensurePersonaFiles(root, raw)
}

func (g fileGrant) ensurePersonaFiles(root string, raw json.RawMessage) error {
	if len(raw) == 0 {
		return nil
	}
	var roster struct {
		Personas []struct {
			ID       string
			Markdown *string
		}
	}
	if err := json.Unmarshal(raw, &roster); err != nil {
		return err
	}
	for _, p := range roster.Personas {
		if p.Markdown == nil || !g.allows("personas/"+p.ID+"/PERSONA.md", false) {
			continue
		}
		if _, err := bossFilePath(p.ID, false); err != nil || strings.Contains(p.ID, "/") {
			return errors.New("invalid persona directory")
		}
		parent, err := bossDirectory(root, "boss/files/personas/"+p.ID, true)
		if err != nil {
			return err
		}
		fd := int(parent.Fd())
		var st unix.Stat_t
		err = unix.Fstatat(fd, "PERSONA.md", &st, unix.AT_SYMLINK_NOFOLLOW)
		if errors.Is(err, unix.ENOENT) {
			err = publishBossFile(fd, "PERSONA.md", *p.Markdown, false)
			if errors.Is(err, unix.EEXIST) {
				err = nil
			}
		} else if err == nil && st.Mode&unix.S_IFMT != unix.S_IFREG {
			err = errors.New("expected a regular persona file")
		}
		if err = errors.Join(err, parent.Close()); err != nil {
			return err
		}
	}
	return nil
}
