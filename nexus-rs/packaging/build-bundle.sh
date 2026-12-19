#!/usr/bin/env bash
# Build an UNSIGNED local bundle of Nexus for Linux or macOS.
#
#   packaging/build-bundle.sh                    # cargo build --release, then bundle
#   packaging/build-bundle.sh --bin PATH         # bundle a program you already built
#
# Output goes to packaging/dist/ (git-ignored), or to $NEXUS_DIST_DIR. Nothing here signs,
# notarizes, uploads or installs anything; see packaging/README.md for what a real release
# still needs.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/.." && pwd)"
out="${NEXUS_DIST_DIR:-$here/dist}"
bin=""

while [ $# -gt 0 ]; do
  case "$1" in
    --bin) bin="${2:?--bin needs a path}"; shift 2 ;;
    -h|--help) sed -n '2,9p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done

version="$(sed -n 's/^version *= *"\(.*\)"/\1/p' "$root/Cargo.toml" | head -n1)"
[ -n "$version" ] || { echo "could not read the version from Cargo.toml" >&2; exit 1; }
arch="$(uname -m)"
os="$(uname -s)"

if [ -z "$bin" ]; then
  (cd "$root" && cargo build --release -p nexus-app --bin nexus)
  target="${CARGO_TARGET_DIR:-$root/target}"
  bin="$target/release/nexus"
fi
[ -x "$bin" ] || { echo "no program at $bin" >&2; exit 1; }

mkdir -p "$out"
case "$os" in
  Linux)
    name="nexus-guard-$version-linux-$arch"
    dir="${out:?}/${name:?}"
    rm -rf "$dir"
    mkdir -p "$dir"
    install -m 0755 "$bin" "$dir/nexus"
    install -m 0644 "$here/linux/nexus-guard.desktop" "$dir/nexus-guard.desktop"
    # The launcher looks the icon up by name ("Icon=nexus-guard") in the icon theme, so the
    # pictures go in a ready-made hicolor tree to copy into ~/.local/share/icons.
    for size in 32 128 512; do
      case "$size" in
        32) src="$here/icons/32x32.png" ;;
        128) src="$here/icons/128x128.png" ;;
        512) src="$here/icons/icon.png" ;;
      esac
      mkdir -p "$dir/icons/hicolor/${size}x${size}/apps"
      install -m 0644 "$src" "$dir/icons/hicolor/${size}x${size}/apps/nexus-guard.png"
    done
    cat > "$dir/README.txt" <<TXT
Nexus Guard $version (unsigned local build)

Run ./nexus to open the control panel. Keep this folder where it is: the login
service that keeps your agents connected points at this copy of "nexus". If you move
it, open Settings > Login service and choose "Use this copy".

To show the icon in your launcher, copy the launcher entry and the pictures:

  mkdir -p ~/.local/share/applications ~/.local/share/icons
  cp nexus-guard.desktop ~/.local/share/applications/
  cp -r icons/hicolor ~/.local/share/icons/

(The entry starts "nexus" from your PATH; edit its Exec= line to the full path of this
copy if it is not on it.)
TXT
    tar -C "$out" -czf "$out/$name.tar.gz" "$name"
    echo "$out/$name.tar.gz"
    ;;
  Darwin)
    name="nexus-guard-$version-macos-$arch"
    dir="${out:?}/${name:?}"
    app="$dir/Nexus Guard.app"
    rm -rf "$dir"
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
    install -m 0755 "$bin" "$app/Contents/MacOS/nexus"
    install -m 0644 "$here/icons/icon.icns" "$app/Contents/Resources/icon.icns"
    sed "s/@VERSION@/$version/g" "$here/macos/Info.plist.in" > "$app/Contents/Info.plist"
    tar -C "$out" -czf "$out/$name.tar.gz" "$name"
    echo "$out/$name.tar.gz"
    echo "Unsigned: macOS will ask you to allow it in System Settings > Privacy & Security."
    ;;
  *)
    echo "unsupported system: $os (on Windows use packaging/build-bundle.ps1)" >&2
    exit 1
    ;;
esac
