#!/usr/bin/env bash
# Builds, signs and publishes a SafeGuard release to GitHub Releases.
#
#   scripts/release.sh 1.0.1               build, sign and publish v1.0.1
#   scripts/release.sh 1.0.1 --dry-run     build and sign only; nothing is pushed
#   scripts/release.sh 1.0.1 --install     also copy the app to /Applications
#   scripts/release.sh 1.0.1 --notes FILE  release notes (Markdown); default: commits since the last tag
#
# Installed copies update themselves with Sparkle from
# https://github.com/rtmo0/safari-safeguard/releases/latest/download/appcast.xml,
# so every release uploads the archive and a one-item appcast.xml. People
# installing by hand get SafeGuard-X.Y.Z.dmg (scripts/make-dmg.sh), with a
# command and a read-me for removing the download quarantine.
#
# Needs: Xcode, rustup, gh (logged in), the "Apple Development" certificate for
# team 9RPGMR27AY, and the Sparkle EdDSA key "safari-safeguard" in the login keychain
# (created once with build/sparkle/bin/generate_keys --account safari-safeguard).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REPO="rtmo0/safari-safeguard"
TEAM_ID="9RPGMR27AY"
SIGNING_IDENTITY="Apple Development"
SPARKLE_VERSION="2.10.1"
# The EdDSA signing key sits in the login keychain under the account it was
# created with, before the project became SafeGuard.
SPARKLE_ACCOUNT="safari-safeguard"
MIN_SYSTEM_VERSION="26.0"

VERSION="${1:-}"
shift || true
DRY_RUN=0
INSTALL=0
NOTES_FILE=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --dry-run) DRY_RUN=1 ;;
    --install) INSTALL=1 ;;
    --notes) NOTES_FILE="$2"; shift ;;
    *) echo "Unknown option: $1" >&2; exit 2 ;;
  esac
  shift
done

die() { echo "error: $*" >&2; exit 1; }
step() { echo; echo "==> $*"; }

[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "usage: scripts/release.sh X.Y.Z [--dry-run] [--install] [--notes FILE]"
TAG="v$VERSION"
cd "$ROOT"

if [[ "$DRY_RUN" -eq 0 ]]; then
  [[ -z "$(git status --porcelain)" ]] || die "the working tree has uncommitted changes"
  [[ "$(git branch --show-current)" == "main" ]] || die "releases are made from main"
  gh auth status >/dev/null 2>&1 || die "gh is not logged in"
  ! git rev-parse -q --verify "refs/tags/$TAG" >/dev/null || die "tag $TAG already exists"
  latest="$(gh release view -R "$REPO" --json tagName --jq .tagName 2>/dev/null || true)"
  if [[ -n "$latest" ]]; then
    newest="$(printf '%s\n%s\n' "${latest#v}" "$VERSION" | sort -V | tail -1)"
    [[ "$newest" == "$VERSION" && "${latest#v}" != "$VERSION" ]] || die "$VERSION is not newer than $latest"
  fi
fi

# Sparkle compares CFBundleVersion, so it must grow with every release.
# The build number is the commit count plus a fixed correction: 1.0.12 shipped as
# build 3397 when the count was 3394, so the bare count would fall below the
# installed build. Never lower or drop this offset; the number stays monotonic
# as long as commits only get added.
BUILD_OFFSET=3
BUILD_NUMBER="$(( $(git rev-list --count HEAD) + BUILD_OFFSET ))"
OUT="$ROOT/build/release/$VERSION"
DERIVED_DATA="$ROOT/build/release/DerivedData"
APP="$DERIVED_DATA/Build/Products/Release/SafeGuard.app"
ARCHIVE_NAME="SafeGuard-$VERSION.zip"
ARCHIVE="$OUT/$ARCHIVE_NAME"
rm -rf "$OUT"
mkdir -p "$OUT"

step "Sparkle tools $SPARKLE_VERSION"
SPARKLE="$ROOT/build/sparkle"
if [[ ! -x "$SPARKLE/bin/sign_update" ]]; then
  mkdir -p "$SPARKLE"
  gh release download "$SPARKLE_VERSION" -R sparkle-project/Sparkle -p "Sparkle-$SPARKLE_VERSION.tar.xz" -D "$SPARKLE" --clobber
  tar -xf "$SPARKLE/Sparkle-$SPARKLE_VERSION.tar.xz" -C "$SPARKLE"
fi

step "Filter engine"
"$ROOT/Packages/filter-engine/scripts/build-xcframework.sh"

# Lists that do not fit the one content blocker ship inside the extension as
# declarativeNetRequest rulesets. They are generated for this build only: the
# manifest and index are put back as they were once the app is built.
step "Extension rulesets"
MANIFEST="$ROOT/SafeGuard Extension/Resources/manifest.json"
RULESET_INDEX="$ROOT/SafeGuardCore/Resources/dnr-rulesets.json"
RULESETS="$ROOT/SafeGuard Extension/Resources/rulesets"
cp "$MANIFEST" "$OUT/manifest.json.orig"
cp "$RULESET_INDEX" "$OUT/dnr-rulesets.json.orig"
restore_rulesets() {
  [[ -f "$OUT/manifest.json.orig" ]] && cp "$OUT/manifest.json.orig" "$MANIFEST"
  [[ -f "$OUT/dnr-rulesets.json.orig" ]] && cp "$OUT/dnr-rulesets.json.orig" "$RULESET_INDEX"
  find "$RULESETS" -name "list-*.json" -delete
}
trap restore_rulesets EXIT
CORE_DERIVED_DATA="$ROOT/build/release/CoreDerivedData"
xcodebuild -project "$ROOT/SafeGuard.xcodeproj" -scheme SafeGuardCore -configuration Debug \
  -destination 'generic/platform=macOS' ARCHS=arm64 ONLY_ACTIVE_ARCH=NO \
  CODE_SIGNING_ALLOWED=NO -derivedDataPath "$CORE_DERIVED_DATA" \
  build > "$OUT/core.log" 2>&1 || die "core build failed; see $OUT/core.log"
"$ROOT/scripts/build-dnr-rulesets.sh" "$CORE_DERIVED_DATA/Build/Products/Debug"
step "Preparing verified offline media tools"
bash "$ROOT/scripts/package-media-tools.sh" "$CORE_DERIVED_DATA/Build/Products/Debug"
rm -rf "$CORE_DERIVED_DATA"

step "Building SafeGuard $VERSION ($BUILD_NUMBER)"
xcodebuild \
  -project "$ROOT/SafeGuard.xcodeproj" \
  -scheme SafeGuard \
  -configuration Release \
  -destination 'generic/platform=macOS' ARCHS=arm64 ONLY_ACTIVE_ARCH=NO \
  -derivedDataPath "$DERIVED_DATA" \
  MARKETING_VERSION="$VERSION" \
  CURRENT_PROJECT_VERSION="$BUILD_NUMBER" \
  DEVELOPMENT_TEAM="$TEAM_ID" \
  CODE_SIGN_STYLE=Manual \
  CODE_SIGN_IDENTITY="$SIGNING_IDENTITY" \
  PROVISIONING_PROFILE_SPECIFIER= \
  CODE_SIGN_INJECT_BASE_ENTITLEMENTS=NO \
  clean build > "$OUT/xcodebuild.log" 2>&1 || {
    grep -E "error:" "$OUT/xcodebuild.log" | sort -u | head -20 >&2
    die "build failed; see $OUT/xcodebuild.log"
  }
[[ -d "$APP" ]] || die "build produced no app; see $OUT/xcodebuild.log"
[[ -s "$APP/Contents/XPCServices/MediaService.xpc/Contents/Resources/MediaTools.zip" ]] || die "missing offline media tools"
restore_rulesets
trap - EXIT
ruleset_count="$(find "$APP/Contents/PlugIns" -path '*/rulesets/list-*.json' | wc -l | tr -d ' ')"
[[ "$ruleset_count" -gt 0 ]] || die "the extension carries no filter rulesets"
echo "Extension rulesets: $ruleset_count"

step "Verifying signature"
codesign --verify --deep --strict "$APP"
signing_info="$(codesign -dv "$APP" 2>&1)"
[[ "$signing_info" == *"TeamIdentifier=$TEAM_ID"* ]] || die "the app is not signed by team $TEAM_ID"
built_version="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$APP/Contents/Info.plist")"
[[ "$built_version" == "$VERSION" ]] || die "built version is $built_version, expected $VERSION"

step "Packaging"
ditto -c -k --sequesterRsrc --keepParent "$APP" "$ARCHIVE"
signature="$("$SPARKLE/bin/sign_update" --account "$SPARKLE_ACCOUNT" "$ARCHIVE")"
[[ "$signature" == *"sparkle:edSignature="* ]] || die "sign_update failed: $signature"

step "Disk image"
DMG="$OUT/SafeGuard-$VERSION.dmg"
"$ROOT/scripts/make-dmg.sh" "$VERSION" "$APP" "$DMG" >/dev/null

if [[ -n "$NOTES_FILE" ]]; then
  cp "$NOTES_FILE" "$OUT/notes.md"
else
  previous_tag="$(git describe --tags --abbrev=0 --match 'v*' 2>/dev/null || true)"
  range="${previous_tag:+$previous_tag..}HEAD"
  git log --no-merges --format='- %s' $range > "$OUT/notes.md"
fi

xml_escape() { sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'; }
notes_html="$(xml_escape < "$OUT/notes.md" | sed -e 's#^- \(.*\)#<li>\1</li>#')"
cat > "$OUT/appcast.xml" <<EOF
<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0" xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <title>SafeGuard</title>
    <link>https://github.com/$REPO</link>
    <item>
      <title>SafeGuard $VERSION</title>
      <pubDate>$(LC_ALL=C date -u '+%a, %d %b %Y %H:%M:%S +0000')</pubDate>
      <sparkle:version>$BUILD_NUMBER</sparkle:version>
      <sparkle:shortVersionString>$VERSION</sparkle:shortVersionString>
      <sparkle:minimumSystemVersion>$MIN_SYSTEM_VERSION</sparkle:minimumSystemVersion>
      <description><![CDATA[<ul>
$notes_html
</ul>]]></description>
      <enclosure url="https://github.com/$REPO/releases/download/$TAG/$ARCHIVE_NAME" type="application/octet-stream" $signature />
    </item>
  </channel>
</rss>
EOF
xmllint --noout "$OUT/appcast.xml"

if [[ "$INSTALL" -eq 1 ]]; then
  step "Installing to /Applications"
  osascript -e 'quit app "SafeGuard"' 2>/dev/null || true
  rm -rf "/Applications/SafeGuard.app"
  ditto "$APP" "/Applications/SafeGuard.app"
fi

if [[ "$DRY_RUN" -eq 1 ]]; then
  step "Dry run: nothing published"
  echo "Archive:  $ARCHIVE"
  echo "Disk image: $DMG"
  echo "Appcast:  $OUT/appcast.xml"
  exit 0
fi

step "Publishing $TAG"
git tag -a "$TAG" -m "SafeGuard $VERSION"
git push origin main "$TAG"
gh release create "$TAG" -R "$REPO" \
  --title "SafeGuard $VERSION" \
  --notes-file "$OUT/notes.md" \
  "$DMG" "$ARCHIVE" "$OUT/appcast.xml"

# A built copy left in DerivedData stays registered with LaunchServices, and
# Safari lists its extensions next to the installed ones. Nothing in build/
# is needed once the release is up.
step "Keeping the disk image in releases/$VERSION/"
RELEASE_DIR="$ROOT/releases/$VERSION"
mkdir -p "$RELEASE_DIR"
cp "$DMG" "$RELEASE_DIR/"
echo "$RELEASE_DIR/$(basename "$DMG")"

step "Removing build products"
LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
for extension in "$APP"/Contents/PlugIns/*.appex; do pluginkit -r "$extension" 2>/dev/null || true; done
"$LSREGISTER" -u "$APP" 2>/dev/null || true
rm -rf "$DERIVED_DATA" "$OUT"
echo
echo "Published https://github.com/$REPO/releases/tag/$TAG"
