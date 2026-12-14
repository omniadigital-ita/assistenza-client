#!/bin/bash
# OmniaRemote for Linux (Debian family): turns the stock package built by build.py into the one for
# occasional customers. Same program files (the binary carries the OmniaRemote profile, see
# src/common.rs OMNIA_PROFILE); what changes is the package around it:
# - no permanent service: no systemd unit, maintainer scripts that only manage /usr/bin/rustdesk;
# - OmniaRemote name and icon, omniaremote:// links;
# - package "omniaremote", which takes the place of a stock "rustdesk" package (same files).
# Usage: repack-deb.sh <rustdesk.deb> <output.deb>
set -euo pipefail
IN=$1
OUT=$2
HERE=$(cd "$(dirname "$0")" && pwd)
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
P=$WORK/pkg

dpkg-deb -R "$IN" "$P"

# No permanent service and nothing that installs one.
rm -rf "$P/usr/share/rustdesk/files" "$P/usr/share/polkit-1"

# Identity.
rm -f "$P/usr/share/applications/rustdesk.desktop" "$P/usr/share/applications/rustdesk-link.desktop"
install -m 644 "$HERE/omniaremote.desktop" "$P/usr/share/applications/omniaremote.desktop"
install -m 644 "$HERE/omniaremote-link.desktop" "$P/usr/share/applications/omniaremote-link.desktop"
rm -rf "$P/usr/share/icons/hicolor"
for s in 256 128 64 32; do
  install -D -m 644 "$HERE/icons/omniaremote-$s.png" "$P/usr/share/icons/hicolor/${s}x${s}/apps/omniaremote.png"
done

# Maintainer scripts.
rm -f "$P/DEBIAN/preinst" "$P/DEBIAN/postinst" "$P/DEBIAN/prerm" "$P/DEBIAN/postrm"
install -m 755 "$HERE/DEBIAN/postinst" "$HERE/DEBIAN/prerm" "$P/DEBIAN/"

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
    ('Depends', keep['Depends']),
    ('Recommends', keep.get('Recommends', '')),
    ('Conflicts', 'rustdesk'),
    ('Replaces', 'rustdesk'),
    ('Description', 'OmniaRemote, assistenza remota di Omnia Digital\n'
                    ' Programma per ricevere assistenza remota dai tecnici di Omnia Digital.\n'
                    ' Basato su RustDesk (AGPL-3.0). Funziona solo mentre e\' aperto: nessun\n'
                    ' servizio sempre attivo.'),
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
