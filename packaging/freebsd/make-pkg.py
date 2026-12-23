#!/usr/bin/env python3
"""Пакет для FreeBSD без самой FreeBSD: make-pkg.py <версия> <бинарник> <корень проекта> <выход.pkg>"""
import hashlib, io, json, sys, tarfile, time

version, binary, root, out = sys.argv[1:]
files = [
    ("/usr/local/bin/easy-tui", binary, 0o755),
    ("/usr/local/share/doc/easy-tui/README.md", f"{root}/README.md", 0o644),
    ("/usr/local/share/doc/easy-tui/LICENSE", f"{root}/LICENSE", 0o644),
    ("/usr/local/share/applications/easy-tui.desktop", f"{root}/packaging/linux/easy-tui.desktop", 0o644),
    ("/usr/local/share/icons/hicolor/scalable/apps/easy-tui.svg", f"{root}/packaging/icon.svg", 0o644),
]
data = {dst: open(src, "rb").read() for dst, src, _ in files}
manifest = {
    "name": "easy-tui",
    "origin": "sysutils/easy-tui",
    "version": version,
    "comment": "Terminal file manager with previews",
    "maintainer": "easy-tui@noreply.invalid",
    "www": "https://github.com/logonasa/easy-tui",
    "abi": "FreeBSD:*:amd64",
    "arch": "freebsd:*:x86:64",
    "prefix": "/usr/local",
    "flatsize": sum(map(len, data.values())),
    "licenselogic": "single",
    "licenses": ["MIT"],
    "desc": "Terminal file manager: panels, previews, archives, content search, network and cloud storage. English and Russian interface.",
    "categories": ["sysutils"],
    "messages": [{"message": "For search, archives, PDF, video and storage: pkg install fzf 7-zip poppler-utils ffmpeg rclone"}],
}
full = dict(manifest, files={d: "1$" + hashlib.sha256(b).hexdigest() for d, b in data.items()})


def add(tar, name, body, mode):
    i = tarfile.TarInfo(name)
    i.size, i.mode, i.mtime, i.uname, i.gname = len(body), mode, int(time.time()), "root", "wheel"
    tar.addfile(i, io.BytesIO(body))


with tarfile.open(out, "w:xz", format=tarfile.PAX_FORMAT) as tar:
    for name, m in (("+COMPACT_MANIFEST", manifest), ("+MANIFEST", full)):
        add(tar, name, json.dumps(m, ensure_ascii=False).encode(), 0o644)
    for dst, _, mode in files:
        add(tar, dst, data[dst], mode)
