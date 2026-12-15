#!/usr/bin/env bash
# Builds SenchMP-<version>-Multiplayer-Windows.zip from tools/tester-release and the release build.
# Usage: tools/tester-release/build-zip.sh [out-dir]   (run from the repo root, after
#   cargo build --release --target x86_64-pc-windows-gnu -p senchmp -p senchmp-server)
set -euo pipefail
ver=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
out=${1:-target/tester}
rel=target/x86_64-pc-windows-gnu/release
dir="$out/SenchMP-$ver"
rm -rf "$dir" && mkdir -p "$dir/mods" "$dir/server" "$dir/presets"
cp "$rel/senchmp.dll" "$dir/mods/senchmp-$ver-lan.dll"
cp "$rel/senchmp-server.exe" "$dir/server/"
cp tools/tester-release/locations.tsv "$dir/presets/"
for f in Host-Server.cmd Host-Server.ps1 Join-Larp.cmd Join-Larp.ps1 Send-Logs.cmd Send-Logs.ps1 START-HERE.md TESTS.md; do
  sed "s/0\.0\.55/$ver/g" "tools/tester-release/$f" > "$dir/$f"
done
# The SenchMP Launcher (A120), when built: cargo build --release --target x86_64-pc-windows-gnu --manifest-path launcher/Cargo.toml
launcher=launcher/target/x86_64-pc-windows-gnu/release/senchmp-launcher.exe
if [ -f "$launcher" ]; then cp "$launcher" "$dir/SenchMP-Launcher.exe"; else echo "note: no launcher build, zip without it" >&2; fi
(cd "$dir" && sha256sum mods/*.dll server/*.exe presets/* *.cmd *.ps1 *.md $(ls *.exe 2>/dev/null) > SHA256SUMS.txt)
(cd "$out" && rm -f "SenchMP-$ver-Multiplayer-Windows.zip" && zip -qr "SenchMP-$ver-Multiplayer-Windows.zip" "SenchMP-$ver")
sha256sum "$out/SenchMP-$ver-Multiplayer-Windows.zip"
# A start for the GitHub release notes. The launcher's updater reads "Launcher x.y.z" from the notes to know whether
# the launcher in the zip is newer than the one running, so keep that line when you edit them.
lver=$(grep -m1 '^version' launcher/Cargo.toml | cut -d'"' -f2)
zsum=$(sha256sum "$out/SenchMP-$ver-Multiplayer-Windows.zip" | cut -d' ' -f1)
cat > "$out/SenchMP-$ver-release-notes.md" <<NOTES
SenchMP $ver · Launcher $lver

Download **SenchMP-$ver-Multiplayer-Windows.zip**, extract it, open \`START-HERE.md\`. Already on Launcher 3.0 or newer? Settings > Updates > Check now installs it for you.

New in $ver:
- (fill in)

SHA-256 of the zip: \`$zsum\`
NOTES
echo "release notes draft: $out/SenchMP-$ver-release-notes.md"
