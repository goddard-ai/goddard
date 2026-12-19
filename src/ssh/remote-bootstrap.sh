set -u
app_version="%VERSION%"
want_protocol="%PROTOCOL%"
waku_dir="$HOME/.goddard"
mkdir -p "$waku_dir" 2>/dev/null || { echo "cannot create $waku_dir" >&2; exit 4; }
chmod 700 "$waku_dir" 2>/dev/null || true

token_file="$waku_dir/daemon-token"
if [ ! -f "$token_file" ]; then
  ( umask 077; LC_ALL=C tr -dc 'a-f0-9' < /dev/urandom | head -c 48 > "$token_file" 2>/dev/null ) \
    || { echo "cannot create daemon token" >&2; exit 5; }
fi
token=$(cat "$token_file")

pid_file="$waku_dir/daemon.pid"
ready_file="$waku_dir/daemon.ready"
bin_dir="$waku_dir/bin"
bin_file="$bin_dir/goddard-daemon"
version_file="$bin_dir/.version"

fetch() {
  if command -v curl >/dev/null 2>&1; then curl -fsSL "$1";
  elif command -v wget >/dev/null 2>&1; then wget -qO- "$1";
  else return 127; fi
}

install_daemon() {
  os=$(uname -s); machine=$(uname -m)
  case "$os/$machine" in
    Linux/x86_64) target=x86_64-unknown-linux-gnu ;;
    Linux/aarch64 | Linux/arm64) target=aarch64-unknown-linux-gnu ;;
    Darwin/arm64) target=aarch64-apple-darwin ;;
    Darwin/x86_64) target=x86_64-apple-darwin ;;
    *) echo "no release mapping for remote platform $os/$machine" >&2; return 1 ;;
  esac
  name="goddard-daemon-$app_version-$target"
  if [ -n "${GODDARD_RELEASES_URL:-}" ]; then
    base="$GODDARD_RELEASES_URL"
  else
    tag="$app_version"
    case "$tag" in v*) ;; *) tag="v$app_version" ;; esac
    base="https://github.com/goddard-ai/goddard/releases/download/$tag"
  fi
  tmp=$(mktemp -d "${TMPDIR:-/tmp}/goddard-daemon.XXXXXX") || return 1
  if ! fetch "$base/$name.tar.gz" >"$tmp/pkg.tar.gz" 2>/dev/null; then
    rm -rf "$tmp"
    echo "no published daemon artifact $name" >&2
    return 8
  fi
  if fetch "$base/$name.tar.gz.sha256" >"$tmp/pkg.sha256" 2>/dev/null; then
    expected=$(sed -n 's/^\([a-fA-F0-9]*\).*/\1/p' "$tmp/pkg.sha256" | head -1)
    if command -v sha256sum >/dev/null 2>&1; then
      actual=$(sha256sum "$tmp/pkg.tar.gz" | cut -d' ' -f1)
    elif command -v shasum >/dev/null 2>&1; then
      actual=$(shasum -a 256 "$tmp/pkg.tar.gz" | cut -d' ' -f1)
    else
      actual=""
    fi
    if [ -n "$expected" ] && [ -n "$actual" ] && [ "$expected" != "$actual" ]; then
      rm -rf "$tmp"
      echo "checksum mismatch on $name" >&2
      return 1
    fi
  fi
  mkdir -p "$bin_dir" || { rm -rf "$tmp"; return 1; }
  tar -xzf "$tmp/pkg.tar.gz" -C "$bin_dir" || { rm -rf "$tmp"; return 1; }
  chmod 755 "$bin_file" 2>/dev/null || true
  printf '%s' "$app_version" >"$version_file"
  rm -rf "$tmp"
}

ready_protocol() {
  sed -n 's/.*"protocolVersion":\([0-9][0-9]*\).*/\1/p' "$ready_file" 2>/dev/null | head -1
}

stop_daemon() {
  if [ -f "$pid_file" ]; then
    pid=$(cat "$pid_file" 2>/dev/null || true)
    if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || true; fi
    rm -f "$pid_file"
  fi
  : >"$ready_file" 2>/dev/null || true
}

start_daemon() {
  : >"$ready_file" 2>/dev/null || true
  GODDARD_DAEMON_TOKEN="$token" nohup "$1" --bind 127.0.0.1:0 \
    >"$ready_file" 2>>"$waku_dir/daemon.log" </dev/null &
  echo $! >"$pid_file"
}

bin=$(command -v goddard-daemon 2>/dev/null || true)
if [ -z "$bin" ]; then
  if [ ! -x "$bin_file" ] || \
     [ "$(cat "$version_file" 2>/dev/null || true)" != "$app_version" ]; then
    install_daemon
    rc=$?
    if [ "$rc" -ne 0 ]; then
      echo "goddard-daemon unavailable on the remote host" >&2
      # Exit 8 means "no published artifact" — the app uploads its bundled
      # daemon. Other codes (checksum failure, no fetcher) are hard errors.
      exit "$rc"
    fi
  fi
  bin="$bin_file"
fi

running=0
if [ -f "$pid_file" ]; then
  pid=$(cat "$pid_file" 2>/dev/null || true)
  if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then running=1; fi
fi
if [ "$running" -eq 1 ]; then
  proto=$(ready_protocol)
  if [ -n "$proto" ] && [ "$proto" != "$want_protocol" ]; then
    # A stale daemon answers with an incompatible wire protocol — stop it and
    # prefer the version-matched copy under ~/.goddard.
    stop_daemon
    running=0
    if [ "$(cat "$version_file" 2>/dev/null || true)" != "$app_version" ]; then
      install_daemon
      rc=$?
      if [ "$rc" -ne 0 ]; then exit "$rc"; fi
    fi
  fi
fi
if [ "$running" -eq 0 ] && [ -x "$bin_file" ] && \
   [ "$(cat "$version_file" 2>/dev/null || true)" = "$app_version" ]; then
  bin="$bin_file"
fi
if [ "$running" -eq 0 ]; then
  start_daemon "$bin"
fi

i=0
while [ ! -s "$ready_file" ]; do
  i=$((i + 1))
  if [ "$i" -gt 100 ]; then
    echo "goddard-daemon did not report ready" >&2
    exit 6
  fi
  sleep 0.1 2>/dev/null || sleep 1
done

proto=$(ready_protocol)
port=$(sed -n 's/.*"address":"[^"]*:\([0-9][0-9]*\)".*/\1/p' "$ready_file" | head -1)
if [ -z "$port" ]; then
  echo "goddard-daemon reported no bound port" >&2
  exit 7
fi
printf '%s\n%s\n%s\n' "$token" "$port" "$proto"
