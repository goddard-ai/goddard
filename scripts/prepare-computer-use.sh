#!/bin/sh
# Both macOS desktops use the same helper toolchain. Print only the path
# to the signed bundle so callers can embed it before signing their app.
set -eu
profile="${1:?missing profile}"
cargo_target_dir="${2:?missing Cargo target directory}"
helper_name="${3:?missing helper name}"
bundle_identifier="${4:?missing application identifier}"
codesign_identity="${5:?missing signing identity}"
waku_cache="${GODDARD_CACHE_DIR:-$HOME/Library/Caches/goddard-build}"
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

printf '%s\n' "$cached_helper_bundle"
