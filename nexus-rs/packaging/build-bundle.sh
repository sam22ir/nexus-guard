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
    cat > "$dir/README.txt" <<TXT
Nexus Guard $version (unsigned local build)

Run ./nexus to open the control panel. Keep this folder where it is: the login
service that keeps your agents connected points at this copy of "nexus". If you move
it, open Settings > Login service and choose "Use this copy".
TXT
    tar -C "$out" -czf "$out/$name.tar.gz" "$name"
    echo "$out/$name.tar.gz"
    ;;
  Darwin)
    name="nexus-guard-$version-macos-$arch"
    dir="${out:?}/${name:?}"
    app="$dir/Nexus Guard.app"
    rm -rf "$dir"
    mkdir -p "$app/Contents/MacOS"
    install -m 0755 "$bin" "$app/Contents/MacOS/nexus"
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
