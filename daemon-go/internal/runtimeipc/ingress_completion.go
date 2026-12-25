package runtimeipc

import "context"

type ingressCompletionKey struct{}
type ingressRecoveryKey struct{}
type ingressAuthorityKey struct{}

// IngressAuthority is the host-authenticated envelope and controller owner of
// a deferred worker. Socket clients cannot supply this context value.
type IngressAuthority struct {
	Request             ForwardedRequest
	Namespace, Instance string
	Epoch               uint64
}

func WithIngressAuthority(ctx context.Context, authority IngressAuthority) context.Context {
	authority.Request.Subject = append([]byte(nil), authority.Request.Subject...)
	return context.WithValue(ctx, ingressAuthorityKey{}, authority)
}

func IngressAuthorityFromContext(ctx context.Context) (IngressAuthority, bool) {
	authority, ok := ctx.Value(ingressAuthorityKey{}).(IngressAuthority)
	return authority, ok
}

// WithIngressRecovery carries an authenticated service observation to the
// managed backend; socket requests cannot supply this context value.
func WithIngressRecovery(ctx context.Context, observed *InspectedIngress) context.Context {
	return context.WithValue(ctx, ingressRecoveryKey{}, observed)
}

func IngressRecoveryFromContext(ctx context.Context) *InspectedIngress {
	value, _ := ctx.Value(ingressRecoveryKey{}).(*InspectedIngress)
	return value
}

// IngressCompletion signals whether a deferred result was durably recorded.
type IngressCompletion struct{ done chan error }

func NewIngressCompletion() *IngressCompletion { return &IngressCompletion{done: make(chan error, 1)} }
func WithIngressCompletion(ctx context.Context, completion *IngressCompletion) context.Context {
	return context.WithValue(ctx, ingressCompletionKey{}, completion)
}
func IngressCompletionFromContext(ctx context.Context) *IngressCompletion {
	value, _ := ctx.Value(ingressCompletionKey{}).(*IngressCompletion)
	return value
}
func (c *IngressCompletion) Done() <-chan error { return c.done }
func (c *IngressCompletion) Finish(err error)   { c.done <- err }
