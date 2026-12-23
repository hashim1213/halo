#!/bin/sh
# Builds Halo, wraps it as a real Mac app and installs it in /Applications,
# so it opens from Spotlight, Launchpad and the Dock. The build copy is made
# in target/bundle.noindex (kept out of Spotlight) and removed after
# installing, so there is only one Halo on the Mac.
# macOS only asks for Microphone and Screen Recording permission for a
# proper app bundle; a bare program just gets silence.
#   ./make-app.sh             build and install
#   ./make-app.sh --no-install  build target/bundle.noindex/Halo.app only
set -e
cd "$(dirname "$0")"

# CMake (to build the speech engine): Homebrew's, or a local copy in tools/.
LOCAL_CMAKE="tools/cmake-py/cmake/data/bin/cmake"
if ! command -v cmake >/dev/null && [ -z "$CMAKE" ] && [ -x "$LOCAL_CMAKE" ]; then
  export CMAKE="$(pwd)/$LOCAL_CMAKE"
fi

cargo build --release

APP="target/bundle.noindex/Halo.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
# Copy beside and rename, so an open Halo isn't disturbed mid-run.
cp target/release/halo-assistant "$APP/Contents/MacOS/.halo-assistant.new"
mv -f "$APP/Contents/MacOS/.halo-assistant.new" "$APP/Contents/MacOS/halo-assistant"

cp Info.plist "$APP/Contents/Info.plist"
cp assets/Halo.icns "$APP/Contents/Resources/Halo.icns"

# Tie macOS permissions to Halo's name rather than this exact build, so
# rebuilding doesn't make macOS forget that Microphone was allowed.
codesign --force --deep --sign - --identifier com.halo.assistant \
  -r='designated => identifier "com.halo.assistant"' "$APP"
echo "Built $(pwd)/$APP"

[ "$1" = "--no-install" ] && exit 0

# Install: copy next to the old one, then swap, so a failed copy never
# leaves /Applications without Halo.
DEST="/Applications/Halo.app"
rm -rf "/Applications/.Halo.app.new"
ditto "$APP" "/Applications/.Halo.app.new"
rm -rf "$DEST"
mv "/Applications/.Halo.app.new" "$DEST"
# Make Spotlight, Launchpad and Finder pick up the new icon and version.
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$DEST"
touch "$DEST"
# Remove the build copy so macOS doesn't list a second Halo.
LSREG=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
"$LSREG" -u "$APP" 2>/dev/null || true
rm -rf "$APP"
echo "Installed $DEST"
