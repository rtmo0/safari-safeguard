#!/bin/bash
set -euo pipefail
# Use the same publisher checksums as MediaService in an isolated directory.
root="$(cd "$(dirname "$0")/.." && pwd)"
products="${1:?Pass the directory containing SafeGuardCore.framework}"
mkdir -p "$root/build"
stage="$(mktemp -d "$root/build/media.XXXXXXXX")"
trap 'rm -rf "$stage"' EXIT
swiftc -parse-as-library -enable-bare-slash-regex -F "$products" -I "$products" -I "$products/include" \
    -framework SafeGuardCore -Xlinker -rpath -Xlinker "$products" \
    "$root/MediaService/MediaTools.swift" "$root/MediaService/ProcessRunner.swift" \
    "$root/scripts/package_media_tools.swift" -o "$stage/prepare"
"$stage/prepare" "$stage"
cd "$stage/MediaTools"
for tool in yt-dlp.dist/yt-dlp_macos ffmpeg ffprobe deno; do
    test -x "$tool" || { echo "Missing $tool" >&2; exit 1; }
    /usr/bin/codesign --verify --strict "$tool"
done
/usr/bin/zip -qry "$stage/MediaTools.zip" yt-dlp.dist ffmpeg ffprobe deno -x '*/.DS_Store' '*/__pycache__/*'
/usr/bin/unzip -tq "$stage/MediaTools.zip"
mv "$stage/MediaTools.zip" "$root/build/MediaTools.zip"
