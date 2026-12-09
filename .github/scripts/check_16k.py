#!/usr/bin/env python3
"""Report whether the 64-bit native libraries in an APK/AAB are ready for 16 KB memory pages.

Google Play requires it for apps targeting Android 15+. Checks every ELF LOAD segment alignment
(>= 0x4000) of lib/arm64-v8a/*.so (base/lib/... in an AAB). Exit 1 if any library is not aligned.
"""
import struct, sys, zipfile

def load_aligns(data):
    if data[:4] != b"\x7fELF" or data[4] != 2:  # 64-bit only
        return None
    e_phoff = struct.unpack_from("<Q", data, 0x20)[0]
    e_phentsize, e_phnum = struct.unpack_from("<HH", data, 0x36)
    out = []
    for i in range(e_phnum):
        off = e_phoff + i * e_phentsize
        p_type = struct.unpack_from("<I", data, off)[0]
        if p_type == 1:  # PT_LOAD
            out.append(struct.unpack_from("<Q", data, off + 0x30)[0])
    return out

bad = 0
with zipfile.ZipFile(sys.argv[1]) as z:
    for n in z.namelist():
        if "lib/arm64-v8a/" in n and n.endswith(".so"):
            aligns = load_aligns(z.read(n))
            ok = aligns is not None and all(a >= 0x4000 for a in aligns)
            bad += not ok
            print(f"{'OK ' if ok else 'NO '} {n}  LOAD align: {[hex(a) for a in aligns or []]}")
print("16 KB pages: OK" if not bad else f"16 KB pages: {bad} library/ies NOT aligned")
sys.exit(1 if bad else 0)
