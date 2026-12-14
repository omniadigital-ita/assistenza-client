#!/bin/bash
# Omnia packages for Linux (Debian family), made from the stock package built by build.py. Same
# program files; the binary already carries the Omnia profile (src/common.rs OMNIA_PROFILE). What
# changes is the package around it.
#
# Variant "remote" (OmniaRemote, occasional customers, profile-remote.json):
# - no permanent service and no maintainer scripts at all: nothing starts at boot, nothing touches
#   systemd, dpkg alone installs and removes the files.
# Variant "contratto" (OmniaAssistenza, PCs under contract, profile.json, built with the
#   omnia-contract feature): permanent root service omniaassistenza.service, enabled at boot,
#   installed by the technician's script.
# Both:
# - their own name and paths (package, /usr/lib/<name>/<name>, /usr/bin/<name>): a RustDesk the
#   customer already has, maybe set up by another IT provider, stays installed and untouched.
#   Config, IPC and the service follow the app name in lower case, which must equal the executable
#   name (src/platform/linux.rs stop_rustdesk_servers, install_service);
# - Omnia name and icon; no URL scheme handler.
# Usage: repack-deb.sh <remote|contratto> <rustdesk.deb> <output.deb>
set -euo pipefail
VARIANT=$1
IN=$2
OUT=$3
HERE=$(cd "$(dirname "$0")" && pwd)
case "$VARIANT" in
  remote)
    NAME=omniaremote
    DESKTOP="$HERE/omniaremote.desktop"
    SUMMARY='OmniaRemote, assistenza remota di Omnia Digital'
    LONG=' Programma per ricevere assistenza remota dai tecnici di Omnia Digital.
 Basato su RustDesk (AGPL-3.0). Funziona solo mentre e'"'"' aperto: nessun
 servizio sempre attivo, nessun avvio automatico.'
    ;;
  contratto)
    NAME=omniaassistenza
    DESKTOP="$HERE/contratto/omniaassistenza.desktop"
    SUMMARY='Omnia Digital Assistenza, accesso remoto per i clienti con contratto'
    LONG=' Programma di assistenza remota non presidiata di Omnia Digital, installato
 dal tecnico sui computer dei clienti con contratto. Basato su RustDesk
 (AGPL-3.0). Servizio permanente omniaassistenza, avviato con il computer.'
    ;;
  *) echo "variant: remote|contratto" >&2; exit 2 ;;
esac
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
P=$WORK/pkg

dpkg-deb -R "$IN" "$P"

# Program: own directory and executable name (the bundle finds lib/ and data/ next to the
# executable, flutter/linux/main.cc).
mkdir -p "$P/usr/lib"
mv "$P/usr/share/rustdesk" "$P/usr/lib/$NAME"
mv "$P/usr/lib/$NAME/rustdesk" "$P/usr/lib/$NAME/$NAME"
rm -rf "$P/usr/lib/$NAME/files" "$P/usr/share/polkit-1" "$P/usr/bin"
mkdir -p "$P/usr/bin"
ln -s "../lib/$NAME/$NAME" "$P/usr/bin/$NAME"

# Identity.
rm -f "$P/usr/share/applications/rustdesk.desktop" "$P/usr/share/applications/rustdesk-link.desktop"
install -m 644 "$DESKTOP" "$P/usr/share/applications/$NAME.desktop"
rm -rf "$P/usr/share/icons/hicolor"
for s in 256 128 64 32; do
  install -D -m 644 "$HERE/icons/omniaremote-$s.png" "$P/usr/share/icons/hicolor/${s}x${s}/apps/$NAME.png"
done

# Maintainer scripts and service.
rm -f "$P/DEBIAN/preinst" "$P/DEBIAN/postinst" "$P/DEBIAN/prerm" "$P/DEBIAN/postrm"
if [ "$VARIANT" = contratto ]; then
  install -D -m 644 "$HERE/contratto/omniaassistenza.service" "$P/usr/lib/systemd/system/omniaassistenza.service"
  install -m 755 "$HERE/contratto/postinst" "$HERE/contratto/prerm" "$HERE/contratto/postrm" "$P/DEBIAN/"
fi

# Control: keep version, architecture and dependencies from build.py; replace the identity.
python3 - "$P/DEBIAN/control" "$NAME" "$SUMMARY" "$LONG" <<'PY'
import sys
path, name, summary, long = sys.argv[1:5]
keep = {}
for line in open(path):
    if ':' in line and not line.startswith(' '):
        k, v = line.split(':', 1)
        keep[k.strip()] = v.strip()
fields = [
    ('Package', name),
    ('Section', 'net'),
    ('Priority', 'optional'),
    ('Version', keep['Version']),
    ('Architecture', keep['Architecture']),
    ('Maintainer', 'Omnia Digital Srl <supporto@omniadigital.it>'),
    ('Homepage', 'https://remote.omniadigital.it'),
    # videoconvert (Wayland capture, libs/scrap/src/wayland/pipewire.rs) is in plugins-base.
    # The service starts --server in the desktop session through sudo and stops it with pkill
    # (src/platform/linux.rs): Debian does not always have sudo.
    ('Depends', keep['Depends'] + ', gstreamer1.0-plugins-base'
        + (', sudo, procps, systemd' if name == 'omniaassistenza' else '')),
    ('Recommends', keep.get('Recommends', '')),
    ('Description', summary + '\n' + long),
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
