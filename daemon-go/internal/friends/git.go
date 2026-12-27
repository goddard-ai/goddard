package friends

import "context"

// Git receives only locally authorized links and configured branch names.
type Git interface {
	Fetch(context.Context, Checkout) error
	Integrate(context.Context, Checkout) (*Stop, error)
	MergeInstead(context.Context, Checkout, Stop) (*Stop, error)
	Reconcile(context.Context, Checkout, Stop) (finished, paused bool, err error)
	Poll(context.Context, Checkout, *Tips, bool) (bool, error)
}
type Checkout struct{ ID, Repo, Origin, Branch string }
type Stop struct {
	Worktree, Operation string
	Temporary           bool
	Files               []string
}
type Tips struct {
	Local, Remote string
	Pending       bool
}
