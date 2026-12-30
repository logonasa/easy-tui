"""Проверка приложения macOS без запуска: python3 check.py easy-tui.app arm64|x86_64 13.0

Каждый исполняемый файл должен быть для нужного процессора и версии macOS, подписан, а его библиотеки — на месте.
"""
import hashlib, os, re, struct, subprocess, sys

app, arch, newest = sys.argv[1:]
newest = tuple(map(int, newest.split(".")))
errors, count = [], 0


def signature(data, at, size):
    """Подпись macOS — хэши страниц файла; arm64 не запускает программу, если они не сходятся."""
    blob = data[at : at + size]
    magic, _, n = struct.unpack_from(">III", blob)
    if magic != 0xFADE0CC0:
        return "непонятная подпись"
    good = 0
    for i in range(n):
        _, off = struct.unpack_from(">II", blob, 12 + 8 * i)
        if struct.unpack_from(">I", blob, off)[0] != 0xFADE0C02:
            continue
        cd = blob[off:]
        hash_at, _, _, slots, limit = struct.unpack_from(">IIIII", cd, 16)
        hsize, kind, _, page = struct.unpack_from(">BBBB", cd, 36)
        algo = {1: hashlib.sha1, 2: hashlib.sha256}.get(kind)
        if algo is None:
            continue
        if limit != at:
            return "подписан не весь файл"
        for k in range(slots):
            part = data[k << page : min((k + 1) << page, limit)]
            if algo(part).digest()[:hsize] != cd[hash_at + k * hsize : hash_at + (k + 1) * hsize]:
                return f"подпись не сходится на странице {k}"
        good += 1
    return "" if good else "нет подписи"


for d, _, files in os.walk(app):
    for f in files:
        p = os.path.join(d, f)
        data = open(p, "rb").read()
        if data[:4] != b"\xcf\xfa\xed\xfe":
            if data[:4] in (b"\xca\xfe\xba\xbe", b"\xce\xfa\xed\xfe"):
                errors.append(f"{p}: неожиданный формат")
            continue
        count += 1
        cpu, _, _, ncmds = struct.unpack_from("<IIII", data, 4)
        if cpu != {"arm64": 0x0100000C, "x86_64": 0x01000007}[arch]:
            errors.append(f"{p}: другой процессор")
        at, signed, minos = 32, False, None
        for _ in range(ncmds):
            cmd, size = struct.unpack_from("<II", data, at)
            if cmd == 0x1D:
                signed = True
                if e := signature(data, *struct.unpack_from("<II", data, at + 8)):
                    errors.append(f"{p}: {e}")
            elif cmd in (0x32, 0x24):
                v = struct.unpack_from("<I", data, at + (12 if cmd == 0x32 else 8))[0]
                minos = (v >> 16, v >> 8 & 255)
            at += size
        if not signed:
            errors.append(f"{p}: нет подписи")
        # официальная сборка rclone объявляет версию macOS, на которой её собирали
        if minos is None or (minos > newest and f != "rclone"):
            errors.append(f"{p}: требует macOS {minos}")
        if "/bin/" in p and not os.access(p, os.X_OK):
            errors.append(f"{p}: не исполняемый")
        out = subprocess.run(["llvm-objdump", "--macho", "--dylibs-used", p], capture_output=True, text=True, check=True).stdout
        for lib in re.findall(r"^\t(\S+) \(", out, re.M):
            if not lib.startswith(("/usr/lib/", "/System/Library/")) and not os.path.exists(
                os.path.join(app, "Contents/Resources/tools/lib", os.path.basename(lib))
            ):
                errors.append(f"{p}: нет библиотеки {lib}")

if count < 8:
    errors.append(f"программ и библиотек всего {count}")
for e in errors:
    print(e, file=sys.stderr)
print(f"проверено программ и библиотек: {count}")
sys.exit(bool(errors))
