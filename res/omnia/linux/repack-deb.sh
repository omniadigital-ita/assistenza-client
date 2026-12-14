#!/bin/bash
# OmniaRemote for Linux (Debian family): turns the stock package built by build.py into the one for
# occasional customers. Same program files (the binary carries the OmniaRemote profile, see
# src/common.rs OMNIA_PROFILE); what changes is the package around it:
# - its own name and paths (package omniaremote, /usr/lib/omniaremote/omniaremote,
#   /usr/bin/omniaremote): a RustDesk the customer already has, maybe set up by another IT
#   provider, stays installed and untouched. Config and IPC follow the app name (OmniaRemote).
# - no permanent service and no maintainer scripts at all: nothing starts at boot, nothing touches
#   systemd, dpkg alone installs and removes the files;
# - OmniaRemote name and icon; no URL scheme handler.
# Usage: repack-deb.sh <rustdesk.deb> <output.deb>
set -euo pipefail
IN=$1
OUT=$2
HERE=$(cd "$(dirname "$0")" && pwd)
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
P=$WORK/pkg

dpkg-deb -R "$IN" "$P"

# Program: own directory and executable name (the bundle finds lib/ and data/ next to the
# executable, flutter/linux/main.cc).
mkdir -p "$P/usr/lib"
mv "$P/usr/share/rustdesk" "$P/usr/lib/omniaremote"
mv "$P/usr/lib/omniaremote/rustdesk" "$P/usr/lib/omniaremote/omniaremote"
rm -rf "$P/usr/lib/omniaremote/files" "$P/usr/share/polkit-1" "$P/usr/bin"
mkdir -p "$P/usr/bin"
ln -s ../lib/omniaremote/omniaremote "$P/usr/bin/omniaremote"

# Identity.
rm -f "$P/usr/share/applications/rustdesk.desktop" "$P/usr/share/applications/rustdesk-link.desktop"
install -m 644 "$HERE/omniaremote.desktop" "$P/usr/share/applications/omniaremote.desktop"
rm -rf "$P/usr/share/icons/hicolor"
for s in 256 128 64 32; do
  install -D -m 644 "$HERE/icons/omniaremote-$s.png" "$P/usr/share/icons/hicolor/${s}x${s}/apps/omniaremote.png"
done

# No maintainer scripts.
rm -f "$P/DEBIAN/preinst" "$P/DEBIAN/postinst" "$P/DEBIAN/prerm" "$P/DEBIAN/postrm"

# Control: keep version, architecture and dependencies from build.py; replace the identity.
python3 - "$P/DEBIAN/control" <<'PY'
import sys
path = sys.argv[1]
keep = {}
for line in open(path):
    if ':' in line and not line.startswith(' '):
        k, v = line.split(':', 1)
        keep[k.strip()] = v.strip()
fields = [
    ('Package', 'omniaremote'),
    ('Section', 'net'),
    ('Priority', 'optional'),
    ('Version', keep['Version']),
    ('Architecture', keep['Architecture']),
    ('Maintainer', 'Omnia Digital Srl <supporto@omniadigital.it>'),
    ('Homepage', 'https://remote.omniadigital.it'),
    # videoconvert (Wayland capture, libs/scrap/src/wayland/pipewire.rs) is in plugins-base.
    ('Depends', keep['Depends'] + ', gstreamer1.0-plugins-base'),
    ('Recommends', keep.get('Recommends', '')),
    ('Description', 'OmniaRemote, assistenza remota di Omnia Digital\n'
                    ' Programma per ricevere assistenza remota dai tecnici di Omnia Digital.\n'
                    ' Basato su RustDesk (AGPL-3.0). Funziona solo mentre e\' aperto: nessun\n'
                    ' servizio sempre attivo, nessun avvio automatico.'),
]
with open(path, 'w') as f:
    for k, v in fields:
        if v:
            f.write(f'{k}: {v}\n')
PY

# Checksums for the files actually shipped.
(cd "$P" && find . -path ./DEBIAN -prune -o -type f -print0 | sed -z 's|^\./||' | sort -z | xargs -0 md5sum > DEBIAN/md5sums)

dpkg-deb --root-owner-group -Zxz -b "$P" "$OUT"
dpkg-deb -I "$OUT"
