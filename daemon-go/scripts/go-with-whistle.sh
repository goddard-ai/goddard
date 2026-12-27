#!/bin/sh
# Run a Go build or test with the same pinned Needle archive as waku-daemon.
set -eu
module=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
command=$1
shift
if [ "$(go env GOOS)/$(go env GOARCH)" != darwin/arm64 ]; then
  exec go "$command" "$@"
fi
pin=$module/../crates/waku-daemon/whistle-engine.pin
value() { sed -n "s/^$1=//p" "$pin"; }
hash=$(value sha256)
dir=${WAKU_NEEDLE_LIB_DIR:-$(go env GOCACHE)/goddard-needle/$hash}
archive=$dir/libneedle.a
if [ ! -f "$archive" ]; then
  mkdir -p "$dir"
  partial=$(mktemp "$dir/needle.XXXXXX")
  trap 'rm -f "$partial"' EXIT
  curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
    --max-redirs 5 --max-filesize 250000000 --max-time 300 --output "$partial" \
    "https://huggingface.co/$(value repo)/resolve/$(value commit)/$(value platform)/libneedle.a"
  test "$(shasum -a 256 "$partial" | cut -d' ' -f1)" = "$hash" || { echo 'Needle checksum mismatch' >&2; exit 1; }
  mv "$partial" "$archive"
fi
test "$(shasum -a 256 "$archive" | cut -d' ' -f1)" = "$hash" || { echo 'Needle checksum mismatch' >&2; exit 1; }
dir=$(CDPATH='' cd -- "$dir" && pwd)
export CGO_ENABLED=1
export CGO_LDFLAGS="\"-L$dir\" ${CGO_LDFLAGS:-}"
exec go "$command" -tags whistle_native "$@"
