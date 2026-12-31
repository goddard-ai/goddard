#!/bin/sh
set -eu

profile="${1:-debug}"
debug_icon_override="${2:-}"
if [ "$#" -gt 2 ] || { [ -n "$debug_icon_override" ] && [ "$debug_icon_override" != "--debug-icon" ]; }; then
  echo "usage: scripts/bundle.sh [debug|release|nightly] [--debug-icon]" >&2
  exit 2
fi
cargo_target_dir="${CARGO_TARGET_DIR:-target}"
go_daemon_candidate="${GODDARD_BUNDLE_GO_DAEMON:-0}"
# Shared build cache (see scripts/cache-dir.ts): worktrees share the codesign
# identity, downloaded SDKs, and compiled helpers instead of resolving them
# per checkout.
waku_cache="${GODDARD_CACHE_DIR:-$HOME/Library/Caches/goddard-build}"
debug_identity_cache="$waku_cache/codesign/debug-identity"
codesign_identity_from_environment=0
if [ -n "${GODDARD_CODESIGN_IDENTITY:-}" ]; then
  codesign_identity="$GODDARD_CODESIGN_IDENTITY"
  codesign_identity_from_environment=1
else
  if [ "$profile" = "debug" ]; then
    preferred_identity="Apple Development:"
    fallback_identity="Developer ID Application:"
  else
    preferred_identity="Developer ID Application:"
    fallback_identity="Apple Development:"
  fi
  codesign_identity=""
  if [ "$profile" = "debug" ] && [ -f "$debug_identity_cache" ]; then
    IFS= read -r cached_identity < "$debug_identity_cache" || cached_identity=""
    if [ -n "$cached_identity" ]; then
      codesign_identity=$(security find-identity -v -p codesigning 2>/dev/null \
        | awk -v identity="$cached_identity" '!/CSSMERR/ && index($0, identity) { print $2; exit }')
    fi
  fi
  if [ -z "$codesign_identity" ]; then
    codesign_identity=$(security find-identity -v -p codesigning 2>/dev/null \
      | awk -v identity="$preferred_identity" '!/CSSMERR/ && index($0, "\"" identity) { print $2; exit }')
  fi
  if [ -z "$codesign_identity" ]; then
    codesign_identity=$(security find-identity -v -p codesigning 2>/dev/null \
      | awk -v identity="$fallback_identity" '!/CSSMERR/ && index($0, "\"" identity) { print $2; exit }')
  fi
  if [ -z "$codesign_identity" ]; then
    codesign_identity="-"
  fi
fi
case "$profile" in
  debug)
    app_name="Goddard Debug"
    helper_name="Goddard Debug Computer Use"
    bundle_identifier="org.goddardai.app.debug"
    icon_file="AppIconDev.icns"
    ;;
  release|nightly)
    app_name="Goddard"
    helper_name="Goddard Computer Use"
    bundle_identifier="org.goddardai.app"
    icon_file="AppIcon.icns"
    ;;
  *)
    echo "usage: scripts/bundle.sh [debug|release|nightly] [--debug-icon]" >&2
    exit 2
    ;;
esac
if [ "$debug_icon_override" = "--debug-icon" ]; then
  icon_file="AppIconDev.icns"
fi
if [ "$profile" = "debug" ] && [ "$codesign_identity_from_environment" = "0" ] && [ "$codesign_identity" != "-" ]; then
  mkdir -p "$(dirname "$debug_identity_cache")"
  printf '%s\n' "$codesign_identity" > "$debug_identity_cache"
fi
debug_adhoc_requirement="=designated => identifier \"$bundle_identifier\""
if [ "${GODDARD_SKIP_CARGO_BUILD:-0}" != "1" ]; then
  cargo_runner=cargo
  if command -v mbx >/dev/null 2>&1; then
    cargo_runner=mbx
  fi
  if [ "$go_daemon_candidate" = "1" ]; then
    "$cargo_runner" build --profile "$profile" --package waku --bin goddard --bin goddard_js_repl --package waku-agent --bin goddard-agent
    if [ -z "${GODDARD_IROH_BIN:-}" ]; then
      "$cargo_runner" build --profile "$profile" --package waku-share --bin goddard-iroh
    fi
    if [ -z "${WAKU_RUNTIME_HOST_BIN:-}" ]; then
      "$cargo_runner" build --profile "$profile" --package waku-runtime-host --bin waku-runtime-host
    fi
  elif [ "$profile" != "debug" ]; then
    "$cargo_runner" build --profile "$profile" --package waku --bin goddard --bin goddard_js_repl --package waku-daemon --bin goddard-daemon --package waku-agent --bin goddard-agent
  else
    "$cargo_runner" build --package waku --bin goddard --bin goddard_js_repl --package waku-daemon --features dev-binary --bin goddard-debug-daemon --package waku-agent --bin goddard-agent
  fi
fi

# The dev watcher builds each lane under its own directory so an in-progress
# bundle never tears the app copy a running instance was launched from.
bundle_default="$cargo_target_dir/$profile/$app_name.app"
if [ "$profile" = "debug" ]; then
  bundle_default="${GODDARD_DATA_DIR:-temp}/debug/$app_name.app"
fi
if [ "$go_daemon_candidate" = "1" ]; then
  bundle_default="$cargo_target_dir/$profile/Goddard Go Candidate.app"
fi
bundle="${GODDARD_BUNDLE_DIR:-$bundle_default}"
contents="$bundle/Contents"
helper_bundle="$contents/Helpers/$helper_name.app"
repl_executable="$contents/Resources/goddard_js_repl"
agent_executable="$contents/Resources/goddard-agent"
daemon_name="goddard-daemon"
if [ "$profile" = "debug" ]; then daemon_name="goddard-debug-daemon"; fi
daemon_executable="$contents/MacOS/$daemon_name"
iroh_executable="$contents/MacOS/goddard-iroh"
runtime_host_executable="$contents/MacOS/waku-runtime-host"
shuru_executable="$contents/Resources/shuru"
swift_module_cache="$cargo_target_dir/$profile/swift-module-cache"
helper_source="resources/computer-use/WakuComputerUse.swift"
helper_sdk_source="resources/computer-use/CuaDriver.swift"
cua_sdk_directory=$(bun scripts/cua-host.ts)
cua_sdk_library="$cua_sdk_directory/libcua_driver_sdk.dylib"
helper_fingerprint="$({
  shasum -a 256 \
    "$helper_source" \
    "$helper_sdk_source" \
    "$cua_sdk_library" \
    "$cua_sdk_directory/cua_driver_abi.h" \
    "$cua_sdk_directory/cua-host.h" \
    resources/computer-use/CUA-LICENSE \
    resources/computer-use/Info.plist
  printf '%s\n' "cua-in-process-v1" "$helper_name" "$bundle_identifier.computer-use" "$codesign_identity" "$(uname -m)-apple-macos13.0"
  xcrun swiftc -version
} | shasum -a 256 | awk '{ print $1 }')"
helper_cache_root="$waku_cache/computer-use/$profile"
helper_cache_entry="$helper_cache_root/$helper_fingerprint"
cached_helper_bundle="$helper_cache_entry/$helper_name.app"

# Keep compiled helpers outside target so `cargo clean` does not force an
# unnecessary Swift rebuild. The fingerprint includes the signing identity so
# switching certificates can never reuse a helper signed as different code.
# The cached app is copied into Goddard's standard Helpers directory as the
# canonical packaged service. Goddard refreshes a stable standalone runtime copy
# from it so Screen Recording is attributed to the helper rather than Goddard.

if [ ! -d "$cached_helper_bundle" ]; then
  helper_cache_staging="$helper_cache_root/.staging-$helper_fingerprint-$$"
  rm -rf "$helper_cache_staging"
  cached_helper_staging="$helper_cache_staging/$helper_name.app"
  cached_helper_contents="$cached_helper_staging/Contents"
  mkdir -p "$cached_helper_contents/MacOS" "$cached_helper_contents/Resources" "$cached_helper_contents/Frameworks" "$swift_module_cache"
  cp resources/computer-use/Info.plist "$cached_helper_contents/Info.plist"
  cp resources/computer-use/CUA-LICENSE "$cached_helper_contents/Resources/"
  cp "$cua_sdk_library" "$cached_helper_contents/Frameworks/"
  printf '%s\n' "$helper_fingerprint" > "$cached_helper_contents/Resources/.goddard-helper-fingerprint"
  plutil -replace CFBundleDisplayName -string "$helper_name" "$cached_helper_contents/Info.plist"
  plutil -replace CFBundleExecutable -string "$helper_name" "$cached_helper_contents/Info.plist"
  plutil -replace CFBundleIdentifier -string "$bundle_identifier.computer-use" "$cached_helper_contents/Info.plist"
  plutil -replace CFBundleName -string "$helper_name" "$cached_helper_contents/Info.plist"
  xcrun swiftc \
    -O \
    -parse-as-library \
    -module-cache-path "$swift_module_cache" \
    -target "$(uname -m)-apple-macos13.0" \
    -import-objc-header "$cua_sdk_directory/cua-host.h" \
    -L "$cached_helper_contents/Frameworks" -lcua_driver_sdk \
    -Xlinker -rpath -Xlinker @executable_path/../Frameworks \
    "$helper_source" "$helper_sdk_source" \
    -o "$cached_helper_contents/MacOS/$helper_name"
  if [ "$codesign_identity" = "-" ]; then
    codesign --force --sign - "$cached_helper_contents/Frameworks/libcua_driver_sdk.dylib"
    codesign --force --sign - "$cached_helper_staging"
  elif [ "$profile" != "debug" ]; then
    codesign --force --options runtime --timestamp --sign "$codesign_identity" "$cached_helper_contents/Frameworks/libcua_driver_sdk.dylib"
    codesign --force --options runtime --timestamp --sign "$codesign_identity" "$cached_helper_staging"
  else
    codesign --force --options runtime --sign "$codesign_identity" "$cached_helper_contents/Frameworks/libcua_driver_sdk.dylib"
    codesign --force --options runtime --sign "$codesign_identity" "$cached_helper_staging"
  fi
  mkdir -p "$helper_cache_root"
  mv "$helper_cache_staging" "$helper_cache_entry"
fi

# Sparkle powers in-app updates. The framework is embedded in the bundle and
# the same distribution's bin/ tools (generate_appcast, sign_update) sign
# releases, so both come from one pinned archive cached outside target/ where
# `cargo clean` cannot evict it. Bump the version and checksum together.
sparkle_version="2.9.4"
sparkle_sha256="ce89daf967db1e1893ed3ebd67575ed82d3902563e3191ca92aaec9164fbdef9"
sparkle_cache_root="$waku_cache/sparkle"
sparkle_cache_entry="$sparkle_cache_root/$sparkle_version"
sparkle_framework_source="$sparkle_cache_entry/Sparkle.framework"

if [ ! -d "$sparkle_framework_source" ]; then
  sparkle_staging="$sparkle_cache_root/.staging-$sparkle_version-$$"
  rm -rf "$sparkle_staging"
  mkdir -p "$sparkle_staging"
  sparkle_archive="$sparkle_staging/Sparkle-$sparkle_version.tar.xz"
  curl -fsSL --retry 3 -o "$sparkle_archive" \
    "https://github.com/sparkle-project/Sparkle/releases/download/$sparkle_version/Sparkle-$sparkle_version.tar.xz"
  echo "$sparkle_sha256  $sparkle_archive" | shasum -a 256 -c - >/dev/null
  tar -xJf "$sparkle_archive" -C "$sparkle_staging" ./Sparkle.framework ./bin
  rm "$sparkle_archive"
  mv "$sparkle_staging" "$sparkle_cache_entry"
fi

# Daemon-only rebuilds clone a complete runtime, retaining the app and helpers.
# The watcher always selects a destination distinct from every live lane.
if [ -n "${GODDARD_BUNDLE_SOURCE:-}" ]; then
  if [ "$profile" != "debug" ] || [ "$GODDARD_BUNDLE_SOURCE" = "$bundle" ]; then
    echo "bundle: runtime reuse requires a distinct debug bundle destination" >&2
    exit 2
  fi
  rm -rf "$bundle"
  mkdir -p "$(dirname "$bundle")"
  cp -R "$GODDARD_BUNDLE_SOURCE" "$bundle"
else
  rm -rf "$bundle"
  mkdir -p "$contents/MacOS" "$contents/Resources/computer-use" "$contents/Resources/skills/goddard-computer-use" "$contents/Helpers"
  cp "$cargo_target_dir/$profile/goddard" "$contents/MacOS/$app_name"
  cp "$cargo_target_dir/$profile/goddard_js_repl" "$repl_executable"
  chmod 755 "$repl_executable"
  cp "$cargo_target_dir/$profile/goddard-agent" "$agent_executable"
  chmod 755 "$agent_executable"
  if [ "$profile" != "debug" ]; then
    # The sandbox VM runner travels with the bundled daemon. The build machine
    # supplies it via GODDARD_SHURU_BIN or the default install location; it
    # must carry the virtualization entitlement to boot VMs once signed.
    shuru_source="${GODDARD_SHURU_BIN:-$HOME/.local/bin/shuru}"
    if [ -x "$shuru_source" ]; then
      cp "$shuru_source" "$shuru_executable"
      chmod 755 "$shuru_executable"
    else
      echo "bundle: no shuru binary at $shuru_source — sandboxed sessions will ask users to install it" >&2
    fi
  fi
  cp resources/Info.plist "$contents/Info.plist"
  cp "resources/$icon_file" "$contents/Resources/AppIcon.icns"
  bun scripts/cua-api.ts "$cached_helper_bundle/Contents/MacOS/$helper_name" "$contents/Resources/skills/goddard-computer-use/SKILL.md"
  frameworks_directory="$contents/Frameworks"
  sparkle_framework="$frameworks_directory/Sparkle.framework"
  mkdir -p "$frameworks_directory"
  cp -R "$sparkle_framework_source" "$sparkle_framework"
  # Goddard is not sandboxed, so Sparkle's XPC services never run; drop them along
  # with the header and module folders so the shipped framework carries no dev
  # artifacts and no unsigned nested code.
  for sparkle_extra in XPCServices Headers PrivateHeaders Modules; do
    rm -rf "$sparkle_framework/$sparkle_extra" \
      "$sparkle_framework/Versions/B/$sparkle_extra"
  done
  plutil -replace CFBundleDisplayName -string "$app_name" "$contents/Info.plist"
  plutil -replace CFBundleExecutable -string "$app_name" "$contents/Info.plist"
  plutil -replace CFBundleIdentifier -string "$bundle_identifier" "$contents/Info.plist"
  plutil -replace CFBundleName -string "$app_name" "$contents/Info.plist"
  cp -R "$cached_helper_bundle" "$helper_bundle"
fi
# Preserve vendored avatar license notices in binary distributions too.
mkdir -p "$contents/Resources/licenses"
cp src/app/boss_moods/agent-LICENSE src/app/boss_moods/avvvatars-LICENSE \
  "$contents/Resources/licenses/"
sparkle_framework="$contents/Frameworks/Sparkle.framework"
if [ "$go_daemon_candidate" = "1" ]; then
  bundle_daemon_directory="$(cd "$contents/MacOS" && pwd)"
  (
    cd daemon-go
    go_ldflags="-X github.com/goddard-ai/goddard/daemon-go/internal/whistle.releaseBuild=1"
    if [ "$profile" = "debug" ]; then go_ldflags="-X main.debugBuild=1"; fi
    CGO_ENABLED=1 GOOS=darwin GOARCH="$(go env GOHOSTARCH)" \
      ./scripts/go-with-whistle.sh build -trimpath -ldflags="$go_ldflags" -o "$bundle_daemon_directory/$daemon_name" ./cmd/goddard-daemon
  )
  install -m 0755 "${GODDARD_IROH_BIN:-$cargo_target_dir/$profile/goddard-iroh}" "$iroh_executable"
  install -m 0755 "${WAKU_RUNTIME_HOST_BIN:-$cargo_target_dir/$profile/waku-runtime-host}" "$runtime_host_executable"
else
  cp "$cargo_target_dir/$profile/$daemon_name" "$daemon_executable"
fi
chmod 755 "$daemon_executable"
# Refresh the CLI alongside a daemon-only rebuild as well.
cp "$cargo_target_dir/$profile/goddard-agent" "$agent_executable"
chmod 755 "$agent_executable"
# Finder info and resource forks on copied resources make codesign reject the
# bundle as "detritus"; strip extended attributes before signing.
xattr -cr "$bundle"
echo "Signing app bundle..." >&2
# Sparkle's nested executables sign first, then the framework, then the app.
# The app's hardened runtime enforces library validation, so the framework must
# carry the same identity as the app or dlopen rejects it at launch. The audio
# input entitlement must ride the signature too: without it the hardened
# runtime refuses the microphone TCC prompt outright and the app never
# registers in System Settings > Privacy & Security > Microphone.
if [ "$codesign_identity" = "-" ]; then
  codesign --force --sign - "$sparkle_framework/Versions/B/Autoupdate"
  codesign --force --sign - "$sparkle_framework/Versions/B/Updater.app"
  codesign --force --sign - "$sparkle_framework"
  codesign --force --identifier "$bundle_identifier.js-repl" --sign - "$repl_executable"
  codesign --force --identifier "$bundle_identifier.agent" --sign - "$agent_executable"
  codesign --force --identifier "$bundle_identifier.daemon" --sign - "$daemon_executable"
  if [ "$go_daemon_candidate" = "1" ]; then
    codesign --force --identifier "$bundle_identifier.iroh" --sign - "$iroh_executable"
    codesign --force --identifier "$bundle_identifier.runtime-host" --sign - "$runtime_host_executable"
  fi
  if [ "$profile" = "debug" ]; then
    # An ordinary ad-hoc signature's designated requirement contains its
    # changing code hash, so macOS TCC treats every rebuild as a different app
    # and repeatedly asks for Files & Folders access. The development-only
    # bundle id is a stable local identity even when no trusted Apple
    # Development certificate is installed.
    codesign --force --identifier "$bundle_identifier" --requirements "$debug_adhoc_requirement" --sign - "$bundle"
  else
    codesign --force --sign - "$bundle"
  fi
elif [ "$profile" != "debug" ]; then
  codesign --force --options runtime --timestamp --sign "$codesign_identity" "$sparkle_framework/Versions/B/Autoupdate"
  codesign --force --options runtime --timestamp --sign "$codesign_identity" "$sparkle_framework/Versions/B/Updater.app"
  codesign --force --options runtime --timestamp --sign "$codesign_identity" "$sparkle_framework"
  codesign --force --options runtime --timestamp --identifier "$bundle_identifier.js-repl" --sign "$codesign_identity" "$repl_executable"
  codesign --force --options runtime --timestamp --identifier "$bundle_identifier.daemon" --sign "$codesign_identity" "$daemon_executable"
  if [ "$go_daemon_candidate" = "1" ]; then
    codesign --force --options runtime --timestamp --identifier "$bundle_identifier.iroh" --sign "$codesign_identity" "$iroh_executable"
    codesign --force --options runtime --timestamp --identifier "$bundle_identifier.runtime-host" --sign "$codesign_identity" "$runtime_host_executable"
  fi
  codesign --force --options runtime --timestamp --identifier "$bundle_identifier.agent" --sign "$codesign_identity" "$agent_executable"
  if [ -f "$shuru_executable" ]; then
    codesign --force --options runtime --timestamp --entitlements scripts/shuru.entitlements --identifier "$bundle_identifier.shuru" --sign "$codesign_identity" "$shuru_executable"
  fi
  codesign --force --options runtime --timestamp --entitlements scripts/goddard.entitlements --sign "$codesign_identity" "$bundle"
else
  codesign --force --options runtime --sign "$codesign_identity" "$sparkle_framework/Versions/B/Autoupdate"
  codesign --force --options runtime --sign "$codesign_identity" "$sparkle_framework/Versions/B/Updater.app"
  codesign --force --options runtime --sign "$codesign_identity" "$sparkle_framework"
  codesign --force --options runtime --identifier "$bundle_identifier.js-repl" --sign "$codesign_identity" "$repl_executable"
  codesign --force --options runtime --identifier "$bundle_identifier.daemon" --sign "$codesign_identity" "$daemon_executable"
  if [ "$go_daemon_candidate" = "1" ]; then
    codesign --force --options runtime --identifier "$bundle_identifier.iroh" --sign "$codesign_identity" "$iroh_executable"
    codesign --force --options runtime --identifier "$bundle_identifier.runtime-host" --sign "$codesign_identity" "$runtime_host_executable"
  fi
  codesign --force --options runtime --identifier "$bundle_identifier.agent" --sign "$codesign_identity" "$agent_executable"
  codesign --force --options runtime --entitlements scripts/goddard.entitlements --sign "$codesign_identity" "$bundle"
fi
if [ "$profile" != "debug" ]; then
  codesign --verify --strict --verbose=2 "$repl_executable"
  codesign --verify --strict --verbose=2 "$daemon_executable"
  if [ "$go_daemon_candidate" = "1" ]; then
    codesign --verify --strict --verbose=2 "$iroh_executable"
    codesign --verify --strict --verbose=2 "$runtime_host_executable"
  fi
  codesign --verify --strict --verbose=2 "$agent_executable"
  if [ -f "$shuru_executable" ]; then
    codesign --verify --strict --verbose=2 "$shuru_executable"
  fi
  codesign --verify --deep --strict --verbose=2 "$bundle"
fi

echo "$bundle"
