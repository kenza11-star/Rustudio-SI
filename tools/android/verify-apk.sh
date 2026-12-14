#!/usr/bin/env bash
# Static packaging, compatibility, and signing checks for the Enhanced distribution.
set -euo pipefail
apk="${1:?APK path}"
abi="${2:-arm64-v8a}"
sdk="${ANDROID_SDK_ROOT:-${ANDROID_HOME:-$HOME/Android/Sdk}}"
bt=$(ls -1d "$sdk"/build-tools/* | sort -V | tail -1)
"$bt/apksigner" verify --verbose --print-certs "$apk"
"$bt/zipalign" -c -P 16 4 "$apk"
info=$("$bt/aapt" dump badging "$apk")
grep -F "package: name='io.github.kenza11star.rustudioenhanced'" <<<"$info"
grep -F "sdkVersion:'28'" <<<"$info"
grep -F "targetSdkVersion:'35'" <<<"$info"
grep -F "launchable-activity: name='io.github.rippelz.rustudio.RustudioActivity'" <<<"$info"
python3 - "$apk" "$abi" <<'PY'
from pathlib import Path
import re, subprocess, sys, tempfile, zipfile
abi=sys.argv[2]
expected={'arm64-v8a','x86_64'} if abi=='universal' else {abi}
with zipfile.ZipFile(sys.argv[1]) as apk, tempfile.TemporaryDirectory() as tmp:
    assert apk.testzip() is None
    assert apk.read('classes.dex').startswith(b'dex\n')
    assert apk.getinfo('assets/resources/api-dump.json').file_size>0
    libs=[n for n in apk.namelist() if n.startswith("lib/") and n.endswith(".so")]
    assert {n.split('/')[1] for n in libs}==expected
    for target in expected:
        assert f'lib/{target}/librustudio_android.so' in libs
    for name in libs:
        lib=Path(tmp)/'lib.so'
        lib.write_bytes(apk.read(name))
        def elf(option): return subprocess.check_output(['readelf','-W',option,lib], text=True)
        loads=[int(line.split()[-1],0) for line in elf('-l').splitlines() if line.lstrip().startswith('LOAD ')]
        abi=name.split('/')[1]
        assert loads and (abi=='armeabi-v7a' or min(loads)>=16384), (name,loads)
        assert {'arm64-v8a':'AArch64','x86_64':'X86-64','armeabi-v7a':'ARM'}[abi] in elf('-h')
        if name.endswith('/librustudio_android.so'):
            assert 'ANativeActivity_onCreate' in elf('--dyn-syms')
            if 'libc++_shared.so' in elf('-d'):
                assert f'lib/{abi}/libc++_shared.so' in libs
        print(name, 'LOAD alignment', loads)
PY
sha256sum "$apk"
