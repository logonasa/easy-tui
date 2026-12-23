#!/usr/bin/env python3
"""Collects the source code of the bundled GPL, LGPL and MPL programs into one archive.

    python3 packaging/fetch-sources.py dist/easy-tui-0.3.0-third-party-sources.tar

Reads packaging/*/tools-*.lock, downloads the conda packages listed there, and takes from each
one its build recipe (with patches) and the original source archives named in the recipe.
Every download is checked against its checksum. Needs zstd.
"""
import concurrent.futures as futures
import glob, hashlib, io, json, os, re, subprocess, sys, tarfile, time, urllib.request, zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CACHE = os.path.join(ROOT, "target", "packages", "sources")
COPYLEFT = re.compile(r"GPL|MPL")


def fetch(url, algorithm, digest):
    path = os.path.join(CACHE, digest)
    for attempt in range(4):
        try:
            if not os.path.exists(path):
                req = urllib.request.Request(url, headers={"User-Agent": "curl/8"})
                with urllib.request.urlopen(req, timeout=60) as r, open(path + ".part", "wb") as f:
                    while chunk := r.read(1 << 20):
                        f.write(chunk)
                os.replace(path + ".part", path)
            with open(path, "rb") as f:
                if hashlib.file_digest(f, algorithm).hexdigest() == digest:
                    return path
            os.remove(path)
            error = "checksum mismatch"
        except OSError as e:
            error = e
        time.sleep(3 * (attempt + 1))
    raise SystemExit(f"cannot download {url}: {error}")


def info(path):
    """The info part of a .conda package: {name: bytes}."""
    with zipfile.ZipFile(path) as z:
        packed = z.read(next(n for n in z.namelist() if n.startswith("info-")))
    raw = subprocess.run(["zstd", "-dc"], input=packed, stdout=subprocess.PIPE, check=True).stdout
    with tarfile.open(fileobj=io.BytesIO(raw)) as t:
        return {m.name: t.extractfile(m).read() for m in t if m.isfile()}


def sources(recipe):
    """[(urls, sha256)] from every `source:` section of a rendered recipe."""
    found, lines, i = [], recipe.splitlines(), 0
    while i < len(lines):
        head = re.match(r"^(\s*(?:- )?)source:\s*$", lines[i])
        i += 1
        if not head:
            continue
        indent, urls, sha, in_url = len(head[1]), [], None, False
        while i < len(lines):
            line = lines[i]
            depth = len(line) - len(line.lstrip())
            if line.strip() and (depth < indent or depth == indent and not line.lstrip().startswith("- ")):
                break
            i += 1
            if m := re.match(r"^\s*(?:- )?url:\s*(\S*)\s*$", line):
                if urls:
                    raise SystemExit(f"no checksum for {urls[0]}")
                urls, in_url = [m[1].strip("'\"")] if m[1] else [], True
            elif in_url and (m := re.match(r"^\s*- (https?://\S+)\s*$", line)):
                urls.append(m[1])
            else:
                in_url = False
                if m := re.match(r"^\s*(?:- )?sha256:\s*['\"]?([0-9a-f]{64})", line):
                    sha = m[1]
            # the address and the checksum come in either order
            if urls and sha and not (in_url and line.rstrip().endswith("url:")):
                found.append((urls, sha))
                urls, sha = [], None
        if urls:
            raise SystemExit(f"no checksum for {urls[0]}")
    return found


def package(item):
    url, md5 = item
    files = info(fetch(url, "md5", md5))
    index = json.loads(files["info/index.json"])
    if not COPYLEFT.search(index.get("license") or ""):
        return None
    platform, name = url.split("/")[-2:]
    name = f"{platform}/{name.removesuffix('.conda')}"
    recipe = files.get("info/recipe/rendered_recipe.yaml") or files.get("info/recipe/meta.yaml") or b""
    return name, index["license"], {n: d for n, d in files.items() if n.startswith("info/recipe/")}, sources(recipe.decode())


def main(out):
    os.makedirs(CACHE, exist_ok=True)
    items = set()
    for lock in glob.glob(os.path.join(ROOT, "packaging", "*", "tools-*.lock")):
        items.update(re.findall(r"^(https://\S+\.conda)#([0-9a-f]{32})", open(lock).read(), re.M))
    with futures.ThreadPoolExecutor(8) as pool:
        packages = sorted(p for p in pool.map(package, sorted(items)) if p)
        archives = {sha: urls for *_, src in packages for urls, sha in src}
        missing = [name for name, _, _, src in packages if not src]
        if missing:
            raise SystemExit(f"no source address in the recipe: {', '.join(missing)}")
        paths = dict(zip(archives, pool.map(lambda s: fetch(archives[s][0], "sha256", s), archives)))

    def add(tar, name, size, stream):
        entry = tarfile.TarInfo(name)
        entry.size, entry.mode = size, 0o644
        tar.addfile(entry, stream)

    names = {sha: f"sources/{sha[:8]}-{os.path.basename(urls[0])}" for sha, urls in archives.items()}
    text = ["Source code of the GPL, LGPL and MPL software bundled with easy-tui.",
            "recipes/ holds the build instructions and patches, sources/ the original archives.", ""]
    with tarfile.open(out, "w") as tar:
        for name, license, recipe, src in packages:
            text.append(f"{name} ({license})")
            text += [f"    {names[sha]}\n    {urls[0]}" for urls, sha in src]
            for n, data in recipe.items():
                add(tar, f"recipes/{name}/{n.removeprefix('info/recipe/')}", len(data), io.BytesIO(data))
        for sha, path in paths.items():
            with open(path, "rb") as f:
                add(tar, names[sha], os.path.getsize(path), f)
        data = "\n".join(text + [""]).encode()
        add(tar, "README.txt", len(data), io.BytesIO(data))
    print(f"{len(packages)} packages, {len(archives)} source archives, {os.path.getsize(out) >> 20} MB")


main(sys.argv[1])
