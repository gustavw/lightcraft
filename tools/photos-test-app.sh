#!/bin/sh
# Build the Phase 1 test application for the guard (docs/apple-photos-integration.md, 10) and put
# it with its launchers in FOLDER. It has its own name, bundle identifier and data folder, so it
# never replaces LightCraft. This script does not start it.
#
#   tools/photos-test-app.sh FOLDER
set -eu
[ $# -eq 1 ] && [ -d "$1" ] || { echo "usage: $0 EXISTING_FOLDER" >&2; exit 2; }
out=$(cd "$1" && pwd)
cd "$(dirname "$0")/.."
cargo build --release --locked -p lightcraft-photokit --example photos_guard
target=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')

name="LightCraft Photos Test"
app="$out/$name.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
cp "$target/release/examples/photos_guard" "$app/Contents/MacOS/photos_guard"
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>photos_guard</string>
  <key>CFBundleIdentifier</key><string>io.github.gustavw.lightcraft-photos-test</string>
  <key>CFBundleName</key><string>LightCraft Photos Test</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>LSMinimumSystemVersion</key><string>27.0</string>
  <key>LSUIElement</key><true/>
  <key>NSPhotoLibraryUsageDescription</key><string>Checks that the open library is the disposable LightCraft test library.</string>
</dict>
</plist>
PLIST
plutil -lint -s "$app/Contents/Info.plist"
codesign --force --sign - "$app"
codesign --verify --strict "$app"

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
chmod -R go+rX "$app"
echo "$app"
