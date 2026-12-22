#!/usr/bin/env bash
# Put finished programs in an archive for the release page.
# Usage: packaging/package.sh linux|windows|macos TARGET FOLDER_WITH_PROGRAMS
set -euo pipefail
cd "$(dirname "$0")/.."
system=$1 target=$2 programs=$3
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
case $system in macos) machine=universal ;; *) machine=x86_64 ;; esac
name=open-niimbot-$version-$system-$machine
folder=dist/$name

fail() {
    echo "$1" >&2
    exit 1
}

# People should not have to install anything first.
case $system in
linux)
    needs() { readelf -d "$programs/$1" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p'; }
    [ -z "$(needs open-niimbot)" ] || fail "open-niimbot is not static: $(needs open-niimbot)"
    # The parts of the C library, which every system has.
    others=$(needs open-niimbot-gui | grep -vE '^(lib(c|m|dl|rt|pthread)|ld-linux-x86-64)\.so' || true)
    [ -z "$others" ] || fail "open-niimbot-gui needs $others"
    ;;
windows)
    for program in "$programs"/*.exe; do
        if grep -qaiE '(vcruntime|msvcp|libgcc_s|libstdc|libwinpthread)[a-z0-9_+-]*\.dll' "$program"; then
            fail "$program needs a runtime that is not part of Windows"
        fi
    done
    ;;
esac

rm -rf "$folder" "$folder".*
mkdir -p "$folder"
cp README.md "$folder"
python=$(command -v python3 || command -v python)
"$python" packaging/licenses.py "$target" > "$folder/LICENSES-libraries.txt"
cp assets/fonts/OFL.txt "$folder/LICENSE-fonts.txt"
[ ! -f LICENSE ] || cp LICENSE "$folder"

case $system in
linux)
    cp "$programs"/open-niimbot "$programs"/open-niimbot-gui packaging/70-niimbot.rules "$folder"
    tar -C dist --owner=0 --group=0 -czf "$folder.tar.gz" "$name"
    ;;
windows)
    cp "$programs"/open-niimbot.exe "$programs"/open-niimbot-gui.exe "$folder"
    if command -v zip > /dev/null; then
        (cd dist && zip -qr "$name.zip" "$name")
    else
        (cd dist && 7z a -bso0 "$name.zip" "$name")
    fi
    ;;
macos)
    contents=$folder/OpenNiimbot.app/Contents
    mkdir -p "$contents/MacOS" "$contents/Resources"
    cp "$programs/open-niimbot-gui" "$contents/MacOS"
    cp "$programs/open-niimbot" "$folder"
    cp assets/icon.icns "$contents/Resources"
    sed "s/VERSION/$version/" packaging/Info.plist > "$contents/Info.plist"
    # Apple chips only run signed programs. This signature costs nothing, but it
    # does not say who made them, so macOS still asks before the first start.
    codesign --force --sign - "$folder/open-niimbot"
    codesign --force --sign - "$folder/OpenNiimbot.app"
    ditto -c -k --keepParent "$folder" "$folder.zip"
    ;;
esac
rm -rf "$folder"
ls -l dist
