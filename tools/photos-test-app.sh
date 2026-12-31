#!/bin/sh
# Build the Phase 1 test application for the guard (docs/apple-photos-integration.md, 10) and put
# it with its launchers in FOLDER. It has its own name, bundle identifier and data folder, so it
# never replaces LightCraft. With `lightcraft`, build LightCraft itself as a test build instead: the
# guard lets it, too, open only the registered test library. This script starts neither.
#
#   tools/photos-test-app.sh FOLDER [lightcraft]
set -eu
[ -d "${1:-}" ] && [ "${2:-lightcraft}" = lightcraft ] || { echo "usage: $0 EXISTING_FOLDER [lightcraft]" >&2; exit 2; }
out=$(cd "$1" && pwd)
cd "$(dirname "$0")/.."
if [ "${2:-}" = lightcraft ]; then
    name="LightCraft for Apple Photos Test" program=lightcraft built=lightcraft
    cargo build --release --locked -p lightcraft
else
    name="LightCraft Photos Test" program=photos_guard built=examples/photos_guard
    cargo build --release --locked -p lightcraft-photokit --example photos_guard
fi
target=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')

app="$out/$name.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
cp "$target/release/$built" "$app/Contents/MacOS/$program"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>$program</string>
  <key>CFBundleIdentifier</key><string>io.github.gustavw.lightcraft-photos-test</string>
  <key>CFBundleName</key><string>$name</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>LSMinimumSystemVersion</key><string>27.0</string>
$([ $program = lightcraft ] || echo '  <key>LSUIElement</key><true/>')
  <key>NSHighResolutionCapable</key><true/>
  <key>NSPhotoLibraryUsageDescription</key><string>Shows and edits the photos of the disposable LightCraft test library.</string>
</dict>
</plist>
PLIST
plutil -lint -s "$app/Contents/Info.plist"
codesign --force --sign - "$app"
codesign --verify --strict "$app"
chmod -R go+rX "$app"
if [ $program = lightcraft ]; then
    echo "$app"
    exit
fi

# `open` makes the application, not Terminal, the one that macOS asks about Photos.
launcher() {
    cat > "$out/$1" <<LAUNCHER
#!/bin/sh
here=\$(cd "\$(dirname "\$0")" && pwd)
report=\$(mktemp)
$2
open -W -n "\$here/$name.app" --args "\$report" $3
cat "\$report"
rm -f "\$report"
LAUNCHER
    chmod 755 "$out/$1"
}
launcher "1 Set up.command" 'echo "Is it true that NO Apple Account is signed in to this macOS account, and that iCloud Photos is off?"
printf "Type yes to confirm: "; read -r answer; [ "$answer" = yes ] || { echo "Stopped."; exit 1; }' 'setup --icloud-off-confirmed'
launcher "2 Register test photos.command" '' 'register "$here/manifest.json"'
launcher "3 Check.command" '' 'check'
launcher "4 Try saving edits.command" 'echo "This edits up to three test photos and reverts them. It can take some minutes."' 'edits'
launcher "5 Try ratings and albums.command" 'echo "This changes ratings, captions, keywords and albums of test photos, and puts them back."
echo "macOS asks each time before something is deleted. READ what it asks about:"
echo "  an album or a folder:                    press Delete"
echo "  the photo mountains-duplicate, 1st time: press Do Not Allow / Cancel"
echo "  the photo mountains-duplicate, 2nd time: press Delete"
echo "Afterwards, recover the photo in Photos > Recently Deleted."
printf "Press Return to start: "; read -r _' 'changes'
echo "$app"
