#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
out=RoomServerKit
profile=${ROOMSERVER_PROFILE:-release}
export MACOSX_DEPLOYMENT_TARGET=13.0 IPHONEOS_DEPLOYMENT_TARGET=17.0
target_dir=${CARGO_TARGET_DIR:-target}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
builds=""
for build in aarch64-apple-darwin:macos aarch64-apple-ios:ios aarch64-apple-ios-sim:ios-sim; do
  case " ${APPLE_PLATFORMS:-macos ios ios-sim} " in *" ${build##*:} "*) builds="$builds $build" ;; esac
done
[ -n "$builds" ] || { echo "apple.sh: APPLE_PLATFORMS='${APPLE_PLATFORMS:-}' names none of macos, ios, ios-sim" >&2; exit 1; }
targets=() cargo_targets=()
for build in $builds; do
  targets+=("${build%%:*}")
  cargo_targets+=(--target "${build%%:*}")
done
if [ -z "${APPLE_PREBUILT:-}" ]; then
  rustup target add "${targets[@]}" >/dev/null
  cargo build --locked --profile "$profile" --lib "${cargo_targets[@]}"
fi
case $profile in dev) built_in=debug ;; *) built_in=$profile ;; esac
rm -rf "$out/RoomServerFFI.xcframework" "$out/build"

plist() {
  cat <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>RoomServerFFI</string>
  <key>CFBundleIdentifier</key><string>io.github.lumysia.nxroomserver</string>
  <key>CFBundleName</key><string>RoomServerFFI</string>
  <key>CFBundlePackageType</key><string>FMWK</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>$1</key><string>$2</string>
</dict></plist>
PLIST
}

args=()
for build in $builds; do
  target=${build%%:*} platform=${build##*:}
  fw="$out/build/$platform/RoomServerFFI.framework"
  if [ "$platform" = macos ]; then
    root="$fw/Versions/A"
    mkdir -p "$root/Headers" "$root/Modules" "$root/Resources"
    plist LSMinimumSystemVersion "$MACOSX_DEPLOYMENT_TARGET" > "$root/Resources/Info.plist"
    ln -s A "$fw/Versions/Current"
    for link in RoomServerFFI Headers Modules Resources; do ln -s "Versions/Current/$link" "$fw/$link"; done
    install=@rpath/RoomServerFFI.framework/Versions/A/RoomServerFFI
  else
    root="$fw"
    mkdir -p "$root/Headers" "$root/Modules"
    plist MinimumOSVersion "$IPHONEOS_DEPLOYMENT_TARGET" > "$root/Info.plist"
    install=@rpath/RoomServerFFI.framework/RoomServerFFI
  fi
  cp "$target_dir/$target/$built_in/libnxroomserver.dylib" "$root/RoomServerFFI"
  install_name_tool -id "$install" "$root/RoomServerFFI"
  cp include/RoomServerFFI.h "$root/Headers/"
  printf 'framework module RoomServerFFI {\n    umbrella header "RoomServerFFI.h"\n    export *\n}\n' > "$root/Modules/module.modulemap"
  args+=(-framework "$fw")
done
xcodebuild -create-xcframework "${args[@]}" -output "$out/RoomServerFFI.xcframework" >/dev/null
rm -rf "$out/build"
