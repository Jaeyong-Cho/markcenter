#!/bin/bash
# Builds markcenter.app around the release binary, and a dmg to install it from: scripts/bundle-macos.sh <output dir>
set -euo pipefail

target=${CARGO_TARGET_DIR:-target}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
app=$1/markcenter.app
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$work/icon.iconset"
cp "$target/release/markcenter" "$app/Contents/MacOS/"

for size in 16 32 128 256 512; do
  sips -z $size $size assets/icon.png --out "$work/icon.iconset/icon_${size}x$size.png" >/dev/null
  sips -z $((size * 2)) $((size * 2)) assets/icon.png --out "$work/icon.iconset/icon_${size}x$size@2x.png" >/dev/null
done
iconutil -c icns "$work/icon.iconset" -o "$app/Contents/Resources/icon.icns"

cat >"$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>markcenter</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundleIdentifier</key><string>io.github.jaeyong-cho.markcenter</string>
  <key>CFBundleName</key><string>markcenter</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
plutil -lint -s "$app/Contents/Info.plist"
codesign --force --sign - "$app"

# Opening the dmg shows the app beside a link to Applications to drag it onto.
mkdir "$work/dmg"
cp -R "$app" "$work/dmg/"
ln -s /Applications "$work/dmg/Applications"
# In steps, since `hdiutil create` attaches the image to fill it. That sometimes stays, or hangs.
hdiutil makehybrid -quiet -hfs -hfs-volume-name markcenter -o "$work/image.dmg" "$work/dmg"
# It notes for each item that it has no place in the Finder. An app that is copied with such a note no
# longer matches its signature, so this clears them in the catalog of the volume (Apple's TN1150).
perl -e '
  open my $image, "+<:raw", $ARGV[0] or die "$ARGV[0]: $!";
  sub part { my ($at, $length) = @_; seek $image, $at, 0; read($image, my $part, $length) == $length or die; $part }
  my $volume = 64 * 512; # after the partition map
  my $header = part($volume + 1024, 512);
  my ($block, $start, $count) = unpack "x40 N x244 N2", $header;
  $header =~ /^H\+/ && unpack("x284 N", $header) == $count or die "The catalog is not in one piece";
  my $at = $volume + $start * $block;
  my $catalog = part($at, $count * $block);
  $catalog =~ s/\0{10}\xff{4}\0{18}/"\0" x 32/ge or die "No notes were found";
  seek $image, $at, 0;
  print $image $catalog;
  close $image or die $!;
' "$work/image.dmg"
hdiutil convert -quiet -ov "$work/image.dmg" -format UDZO -o "$1/markcenter-macos-arm64.dmg"
