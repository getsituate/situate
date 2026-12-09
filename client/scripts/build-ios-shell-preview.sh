#!/usr/bin/env bash
set -euo pipefail
umask 077

platform=simulator
sdk=iphonesimulator
minimum_ios=17.0
triple="arm64-apple-ios${minimum_ios}-simulator"
slice=ios-arm64_x86_64-simulator
info=basic_Info_Simulator.plist
if [[ ${1:-} == --device ]]; then
    shift
    platform=device
    sdk=iphoneos
    triple="arm64-apple-ios${minimum_ios}"
    slice=ios-arm64
    info=basic_Info.plist
fi
if [[ $(uname -m) != arm64 || $# -gt 1 || ( $platform == simulator && $# != 1 ) || ( $# == 1 && ! ${1:-} =~ ^[0-9A-Fa-f-]{36}$ ) ]]; then
    printf '%s\n' 'Usage: bash client/scripts/build-ios-shell-preview.sh DESTINATION_UUID | --device (Apple Silicon)' >&2
    exit 2
fi
destination=${1:-}
client=$(cd "$(dirname "$0")/.." && pwd -P)
mkdir -p "$client/target"
work=$(mktemp -d "$client/target/ios-shell-preview.XXXXXX")
if [[ $work =~ [[:space:]] ]]; then
    printf '%s\n' 'The Dash build requires a checkout path without whitespace.' >&2
    exit 2
fi
kit="$work/kit"
mkdir -p "$kit" "$work/ios_system" "$work/dash" "$work/automake" "$work/dash-build"

fetch() {
    local url=$1 digest=$2 file=$3
    curl --fail --silent --show-error --location --max-time 120 "$url" -o "$file"
    printf '%s  %s\n' "$digest" "$file" | shasum -a 256 -c >&2
}

core=f187d27373865977db4705b38d3a35eec13415ec
dash=dbbbdfed7522a5cc37bf74d12abd37f364b6939b
fetch "https://codeload.github.com/holzschu/ios_system/tar.gz/$core" a7b8881369549973ae46bd362702b92980abafdbd2537befa3c339b94029d38b "$work/core.tar.gz"
fetch "https://codeload.github.com/holzschu/dash_iOS/tar.gz/$dash" d7ada506a8a2f4cf3b6e1388279aa872cf3927a95d9eb5349e273b56d70f358c "$work/dash.tar.gz"
fetch https://ftp.gnu.org/gnu/automake/automake-1.19.tar.xz e3e2c2e3abf37898138db5b6c1d1dc35c9160c5978be7947d2c741705251d445 "$work/automake.tar.xz"
tar -xzf "$work/core.tar.gz" --strip-components 1 -C "$work/ios_system"
tar -xzf "$work/dash.tar.gz" --strip-components 1 -C "$work/dash"
tar -xJf "$work/automake.tar.xz" --strip-components 1 -C "$work/automake"
(cd "$work/ios_system" && patch --batch -p1 < "$client/app/src-tauri/ios-shell/ios-system-cancel-wait.patch") >&2
(cd "$work/dash" && patch --batch -p1 < "$client/app/src-tauri/ios-shell/dash-compound-redirections.patch") >&2
for name in compile install-sh missing; do
    if [[ -L $work/dash/$name ]]; then unlink "$work/dash/$name"; fi
    cp -p "$work/automake/lib/$name" "$work/dash/$name"
done
# Upstream debug messages contain command arguments, which are workspace data.
python3 - "$work/ios_system/ios_system.m" <<'PY'
from pathlib import Path
import sys
p = Path(sys.argv[1])
source = p.read_text()
anchor = '#include <sys/resource.h>\n'
assert source.count(anchor) == 1
p.write_text(source.replace(anchor, anchor + '#define NSLog(...) ((void)0)\n'))
PY

build_args=(--project-path "$work/ios_system/ios_system.xcodeproj" --scheme ios_system
    --configuration Release --derived-data-path "$work/core-build" --prefer-xcodebuild
    --json "{\"extraArgs\":[\"CODE_SIGNING_ALLOWED=NO\",\"ARCHS=arm64\",\"IPHONEOS_DEPLOYMENT_TARGET=${minimum_ios}\"]}")
if [[ $platform == simulator ]]; then
    build_args+=(--simulator-id "$destination")
fi
xcodebuildmcp "$platform" build "${build_args[@]}" >&2
frameworks="$work/core-build/Build/Products/Release-$sdk"
flags="-target $triple -isysroot $(xcrun --sdk "$sdk" --show-sdk-path)"
settings="$flags -DJOBS=0 -Dstat64=stat -Dlstat64=lstat -Dfstat64=fstat -DUSE_GLIBC_STDIO=1 -DFLUSHERR=1 -I$work/dash"
(
    cd "$work/dash-build"
    ac_cv_func_strchrnul=no "$work/dash/configure" --build=aarch64-apple-darwin --host=arm64-apple-darwin \
        cross_compiling=yes --without-libedit --disable-dependency-tracking \
        CC=clang CXX=clang++ CC_FOR_BUILD="clang -isysroot $(xcrun --sdk macosx --show-sdk-path) -DJOBS=0" \
        CFLAGS="-std=gnu17 $settings" CXXFLAGS="$settings" CPPFLAGS="$settings" \
        LDFLAGS="$flags -dynamiclib -F$frameworks -framework ios_system"
    make -j4
) >&2
ditto "$frameworks/ios_system.framework" "$kit/ios_system.framework"
mkdir "$kit/dash.framework"
cp "$work/dash-build/src/dash" "$kit/dash.framework/dash"
cp "$work/dash/$info" "$kit/dash.framework/Info.plist"
if [[ $platform == simulator ]]; then
    plutil -remove UIRequiredDeviceCapabilities "$kit/dash.framework/Info.plist"
fi
plutil -replace CFBundleExecutable -string dash "$kit/dash.framework/Info.plist"
plutil -replace CFBundleIdentifier -string Nicolas-Holzschuch.dash "$kit/dash.framework/Info.plist"
plutil -replace CFBundleName -string dash "$kit/dash.framework/Info.plist"
plutil -replace MinimumOSVersion -string "$minimum_ios" "$kit/dash.framework/Info.plist"
install_name_tool -id @rpath/dash.framework/dash "$kit/dash.framework/dash" >&2

release=https://github.com/holzschu/ios_system/releases/download/v3.0.6
fetch "$release/commandDictionary.plist" 7911fe0e7b1a9eb2c1ba761fe728fc3ede50093d29beb9735c0d8bb4201100b3 "$work/commandDictionary.plist"
for name in files shell text; do
    case "$name" in
        files) digest=5db63958f686cc79f107bafd0d50feff32fb2b64d0dd976478c5dd405f7600b0 ;;
        shell) digest=89da3b8bd7f83e42a2311aeac54c38acc7a2f9c2fc0d0d27f75897b393cdfec2 ;;
        text) digest=9eef16c23ddaa03d5f28ce2183737b1dbdcfb06e6dc46035a404d9e0f3828604 ;;
    esac
    fetch "$release/$name.xcframework.zip" "$digest" "$work/$name.zip"
    ditto -x -k "$work/$name.zip" "$work"
    ditto "$work/$name.xcframework/$slice/$name.framework" "$kit/$name.framework"
done
python3 "$client/scripts/ios-shell-catalog.py" "$work/commandDictionary.plist" "$kit"
cp "$client/app/src-tauri/ios-shell/extraCommandsDictionary.plist" "$kit/extraCommandsDictionary.plist"
{
    printf 'ios_system and bundled Unix utilities\n\n'
    awk '1' "$work/ios_system/LICENSE"
    printf '\nDash and its contributors\n\n'
    awk '1' "$work/dash/COPYING"
    printf '\n'
    awk '1' "$client/app/src-tauri/ios-shell/UTILITY-NOTICES.txt"
} > "$kit/ShellNotices.txt"
printf '%s\n' "$kit"
