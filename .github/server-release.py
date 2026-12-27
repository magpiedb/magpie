"""The download archives of magpie-server: pack, read back, checksums, the publish gate. Called by
.github/server-release.sh (read its head first); python3 3.9 or newer, no package outside the standard library.

    server-release.py version                        the version of magpie-server (cargo metadata)
    server-release.py ref <ref>                      exit 0 only when <ref> is refs/tags/v<version>
    server-release.py pack <platform> <binary> <dir> <dir>/magpie-server-<version>-<platform>.tar.gz
    server-release.py inspect <archive>              the checks of `check` on one archive
    server-release.py sums <dir>                     <dir>/SHA256SUMS of the archives in <dir>
    server-release.py check <ref> <dir>              the publish gate (below)
    server-release.py self-test

An archive holds one folder magpie-server-<version>-<platform>/ with exactly three files: magpie-server (mode 755),
LICENSE (the repo's), README.md (crates/server/dist/README.md with the version and platform). `pack` writes the same
bytes for the same binary and commit: sorted entries, owner 0, the commit time, no extended attributes, gzip without a
name or time.

`check` passes only when: the ref is the release tag; <dir> holds the 4 archives of this version and SHA256SUMS,
nothing else; SHA256SUMS has one right line per archive; every archive has the layout above; every binary is of its
platform (the CPU in the header), was built without a test feature of magpiedb (.github/release-check.sh), and, on
Linux, has no symbol table and needs no glibc newer than 2.17, on macOS runs on macOS 11.0 and newer and, for arm64,
has a code signature (macOS kills an arm64 program without one; Apple's linker signs only arm64, and an x86_64 program
needs none).
"""
import gzip
import hashlib
import io
import json
import os
import re
import struct
import subprocess
import sys
import tarfile
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
# The name in the archive -> (the Rust target, the file format, the CPU in its header).
ARM64_MACHO = 0x0100000C  # the CPU type of arm64 in a Mach-O header
PLATFORMS = {
    "macos-arm64": ("aarch64-apple-darwin", "macho", ARM64_MACHO),
    "macos-x64": ("x86_64-apple-darwin", "macho", 0x01000007),
    "linux-x64": ("x86_64-unknown-linux-gnu", "elf", 0x3E),
    "linux-arm64": ("aarch64-unknown-linux-gnu", "elf", 0xB7),
}
GLIBC_MAX = (2, 17)  # the Linux builds link against glibc 2.17 (cargo zigbuild --target <target>.2.17)
MACOS_MIN = (11, 0)  # MACOSX_DEPLOYMENT_TARGET of the macOS builds
SUMS = "SHA256SUMS"


def fail(msg):
    print("server-release: " + msg, file=sys.stderr)
    sys.exit(1)


def version():
    out = subprocess.run(["cargo", "metadata", "--no-deps", "--format-version", "1"], cwd=ROOT, check=True,
                         capture_output=True, text=True).stdout
    v = [p["version"] for p in json.loads(out)["packages"] if p["name"] == "magpie-server"]
    return v[0] if len(v) == 1 else ""


def plain_version(v):
    """MAJOR.MINOR.PATCH only: a pre-release part is refused until a release needs one (as .github/release-ref.sh)."""
    return re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", v) is not None


def ref_problem(ref, v):
    if not plain_version(v):
        return f"the version '{v}' of magpie-server is not MAJOR.MINOR.PATCH: no upload"
    if ref != f"refs/tags/v{v}":
        return f"this run is of {ref}; publish=true needs the tag refs/tags/v{v} (the version of magpie-server). No upload. A dry run: publish=false"
    return None


def archive_name(v, platform):
    return f"magpie-server-{v}-{platform}.tar.gz"


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


# --- the binary -----------------------------------------------------------------------------------------------------

def elf_problems(data, machine):
    if data[:4] != b"\x7fELF" or data[4] != 2 or data[5] != 1:
        return ["not a 64-bit little-endian ELF file"]
    out = []
    (e_machine,) = struct.unpack_from("<H", data, 18)
    if e_machine != machine:
        out.append(f"the CPU in the ELF header is 0x{e_machine:x}, want 0x{machine:x}")
    # The section names: a binary that still has .symtab (or debug info) was not stripped.
    (shoff,) = struct.unpack_from("<Q", data, 40)
    shentsize, shnum, shstrndx = struct.unpack_from("<HHH", data, 58)
    if shoff and shnum:
        def section(i):
            return struct.unpack_from("<IIQQQQIIQQ", data, shoff + i * shentsize)
        str_off, str_size = section(shstrndx)[4], section(shstrndx)[5]
        names = data[str_off:str_off + str_size]
        for i in range(shnum):
            n = section(i)[0]
            name = names[n:names.index(b"\0", n)].decode("latin-1")
            if name == ".symtab" or name.startswith(".debug_"):
                out.append(f"not stripped: it has a section {name}")
    glibc = {tuple(int(x) for x in m.groups() if x is not None) for m in re.finditer(rb"GLIBC_(\d+)\.(\d+)(?:\.(\d+))?", data)}
    if not glibc:
        out.append("needs no glibc version: not a glibc build")
    elif max(glibc)[:2] > GLIBC_MAX:
        newest = ".".join(map(str, max(glibc)))
        out.append(f"needs glibc {newest}; the release promises {GLIBC_MAX[0]}.{GLIBC_MAX[1]}")
    return out


def macho_problems(data, cputype):
    if data[:4] != b"\xcf\xfa\xed\xfe":
        return ["not a 64-bit Mach-O file"]
    out = []
    cpu, _, _, ncmds = struct.unpack_from("<iiII", data, 4)
    if cpu & 0xFFFFFFFF != cputype:
        out.append(f"the CPU in the Mach-O header is 0x{cpu & 0xFFFFFFFF:x}, want 0x{cputype:x}")
    off, minos, signed = 32, None, False
    for _ in range(ncmds):
        cmd, size = struct.unpack_from("<II", data, off)
        if cmd == 0x32:  # LC_BUILD_VERSION
            (v,) = struct.unpack_from("<I", data, off + 12)
            minos = (v >> 16, (v >> 8) & 0xFF)
        elif cmd == 0x24:  # LC_VERSION_MIN_MACOSX (an older form)
            (v,) = struct.unpack_from("<I", data, off + 8)
            minos = (v >> 16, (v >> 8) & 0xFF)
        elif cmd == 0x1D:  # LC_CODE_SIGNATURE
            signed = True
        off += size
    if minos is None:
        out.append("no minimum macOS version in the header")
    elif minos > MACOS_MIN:
        out.append(f"needs macOS {minos[0]}.{minos[1]}; the release promises {MACOS_MIN[0]}.{MACOS_MIN[1]}")
    # Apple's linker signs an arm64 program (ad hoc) and not an x86_64 one; macOS runs an x86_64 program without one.
    if not signed and cputype == ARM64_MACHO:
        out.append("no code signature (macOS kills an arm64 program without one)")
    return out


def binary_problems(data, platform):
    _, kind, cpu = PLATFORMS[platform]
    return elf_problems(data, cpu) if kind == "elf" else macho_problems(data, cpu)


def test_feature_problem(data):
    """.github/release-check.sh is the one place that knows the mark of a test feature: it reads a file."""
    with tempfile.NamedTemporaryFile(delete=False) as f:
        f.write(data)
    try:
        r = subprocess.run([os.path.join(ROOT, ".github", "release-check.sh"), f.name], capture_output=True, text=True)
    finally:
        os.unlink(f.name)
    return None if r.returncode == 0 else "built with a test feature of magpiedb (.github/release-check.sh)"


# --- the archive ----------------------------------------------------------------------------------------------------

def readme(v, platform):
    with open(os.path.join(ROOT, "crates", "server", "dist", "README.md")) as f:
        return f.read().replace("@VERSION@", v).replace("@PLATFORM@", platform).encode()


def license_bytes():
    with open(os.path.join(ROOT, "LICENSE"), "rb") as f:
        return f.read()


def commit_time():
    if "SOURCE_DATE_EPOCH" in os.environ:
        return int(os.environ["SOURCE_DATE_EPOCH"])
    r = subprocess.run(["git", "log", "-1", "--format=%ct"], cwd=ROOT, capture_output=True, text=True)
    return int(r.stdout.strip()) if r.returncode == 0 and r.stdout.strip() else 0


def write_archive(path, top, files, mtime):
    """files: (name, bytes, mode), in this order. A plain ustar file: every tar reads it."""
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w", format=tarfile.USTAR_FORMAT) as tar:
        def info(name, mode, size, kind):
            t = tarfile.TarInfo(name)
            t.mode, t.size, t.type, t.mtime = mode, size, kind, mtime
            t.uid = t.gid = 0
            t.uname = t.gname = ""
            return t
        tar.addfile(info(top + "/", 0o755, 0, tarfile.DIRTYPE))
        for name, data, mode in files:
            tar.addfile(info(f"{top}/{name}", mode, len(data), tarfile.REGTYPE), io.BytesIO(data))
    with open(path, "wb") as f, gzip.GzipFile(filename="", mode="wb", fileobj=f, mtime=0, compresslevel=9) as gz:
        gz.write(raw.getvalue())


def pack(platform, binary, out_dir, v):
    if platform not in PLATFORMS:
        fail(f"unknown platform {platform}: one of {', '.join(PLATFORMS)}")
    if not plain_version(v):
        fail(f"the version '{v}' of magpie-server is not MAJOR.MINOR.PATCH")
    with open(binary, "rb") as f:
        data = f.read()
    problems = binary_problems(data, platform)
    if problems:
        fail(f"{binary} is not a release binary of {platform}: " + "; ".join(problems))
    os.makedirs(out_dir, exist_ok=True)
    name = archive_name(v, platform)
    files = [("LICENSE", license_bytes(), 0o644), ("README.md", readme(v, platform), 0o644), ("magpie-server", data, 0o755)]
    path = os.path.join(out_dir, name)
    write_archive(path, name[: -len(".tar.gz")], files, commit_time())
    return path


def archive_problems(path, v, deep=True):
    """Everything `check` asks of one archive. deep: also the test-feature check (it starts a shell per binary)."""
    name = os.path.basename(path)
    platform = next((p for p in PLATFORMS if name == archive_name(v, p)), None)
    if platform is None:
        return [f"{name} is not the name of an archive of magpie-server {v}"]
    top = name[: -len(".tar.gz")]
    want = {top + "/": (tarfile.DIRTYPE, 0o755), top + "/LICENSE": (tarfile.REGTYPE, 0o644),
            top + "/README.md": (tarfile.REGTYPE, 0o644), top + "/magpie-server": (tarfile.REGTYPE, 0o755)}
    out, got = [], {}
    try:
        with tarfile.open(path, "r:gz") as tar:
            for m in tar.getmembers():
                key = m.name + "/" if m.isdir() and not m.name.endswith("/") else m.name
                if key in got:
                    out.append(f"{name}: {m.name} twice")
                got[key] = (m.type, m.mode, tar.extractfile(m).read() if m.isfile() else None)
    except (tarfile.TarError, OSError, EOFError) as e:
        return [f"{name}: not a readable .tar.gz: {e}"]
    for key in sorted(set(got) - set(want)):
        out.append(f"{name}: an extra entry {key}")
    for key, (kind, mode) in want.items():
        if key not in got:
            out.append(f"{name}: no {key}")
        elif got[key][:2] != (kind, mode):
            out.append(f"{name}: {key} has type {got[key][0]!r} and mode {oct(got[key][1])}, want {kind!r} and {oct(mode)}")
    if out:
        return out
    if got[top + "/LICENSE"][2] != license_bytes():
        out.append(f"{name}: LICENSE is not the LICENSE of this repo")
    if got[top + "/README.md"][2] != readme(v, platform):
        out.append(f"{name}: README.md is not crates/server/dist/README.md of {v} and {platform}")
    data = got[top + "/magpie-server"][2]
    out += [f"{name}: magpie-server: {p}" for p in binary_problems(data, platform)]
    if deep:
        p = test_feature_problem(data)
        if p:
            out.append(f"{name}: magpie-server: {p}")
    return out


def write_sums(d):
    names = sorted(n for n in os.listdir(d) if n.endswith(".tar.gz"))
    if not names:
        fail(f"no .tar.gz in {d}")
    with open(os.path.join(d, SUMS), "w") as f:
        for n in names:
            f.write(f"{sha256(os.path.join(d, n))}  {n}\n")
    return names


def check_problems(ref, d, v, deep=True):
    p = ref_problem(ref, v)
    if p:
        return [p]
    if not os.path.isdir(d):
        return [f"no folder {d}"]
    want = {archive_name(v, p) for p in PLATFORMS} | {SUMS}
    have = set(os.listdir(d))
    out = [f"{d} has no {n}" for n in sorted(want - have)] + [f"{d} has {n}, which is not a file of the release" for n in sorted(have - want)]
    if out:
        return out
    with open(os.path.join(d, SUMS)) as f:
        lines = f.read().splitlines()
    listed = {}
    for line in lines:
        m = re.fullmatch(r"([0-9a-f]{64})  (\S+)", line)
        if not m or m.group(2) in listed:
            out.append(f"{SUMS}: a wrong line: {line!r}")
        else:
            listed[m.group(2)] = m.group(1)
    for n in sorted(want - {SUMS}):
        if n not in listed:
            out.append(f"{SUMS} has no line for {n}")
        elif listed[n] != sha256(os.path.join(d, n)):
            out.append(f"{SUMS}: the sum of {n} is wrong")
    for n in sorted(set(listed) - want):
        out.append(f"{SUMS} lists {n}, which is not a file of the release")
    for n in sorted(want - {SUMS}):
        out += archive_problems(os.path.join(d, n), v, deep)
    return out


# --- the self-test --------------------------------------------------------------------------------------------------

def fake_elf(machine, glibc=b"GLIBC_2.17", symtab=False):
    """A 64-bit ELF header with the machine, a section table (.shstrtab, and .symtab if asked) and a glibc version."""
    names = b"\0.shstrtab\0.symtab\0"
    body = names + glibc + b"\0"
    shoff = 64 + len(body)
    sections = [(0, 0, 0, 0, 0, 0, 0, 0, 0, 0), (1, 3, 0, 0, 64, len(names), 0, 0, 1, 0)]
    if symtab:
        sections.append((11, 2, 0, 0, 0, 0, 0, 0, 8, 24))
    head = b"\x7fELF" + bytes([2, 1, 1]) + bytes(9)
    head += struct.pack("<HHIQQQIHHHHHH", 3, machine, 1, 0, 0, shoff, 0, 64, 56, 0, 64, len(sections), 1)
    return head + body + b"".join(struct.pack("<IIQQQQIIQQ", *s) for s in sections)


def fake_macho(cputype, minos=(11, 0), signed=True):
    cmds = struct.pack("<IIIIII", 0x32, 24, 1, (minos[0] << 16) | (minos[1] << 8), 0x000F0000, 0)
    if signed:
        cmds += struct.pack("<IIII", 0x1D, 16, 0, 0)
    head = b"\xcf\xfa\xed\xfe" + struct.pack("<iiIIII", cputype, 0, 2, 2 if signed else 1, len(cmds), 0) + bytes(4)
    return head + cmds


def self_test():
    v = version()
    print(f"server-release: self-test with the version {v} of magpie-server")
    fails = 0

    def expect(want_ok, what, problems):
        nonlocal fails
        ok = not problems
        if ok == want_ok:
            print(f"  ok: {what} ({'passes' if ok else 'refused: ' + problems[0]})")
        else:
            fails += 1
            print(f"  WRONG: {what}: {'passes' if ok else 'refused: ' + '; '.join(problems)}, want {'passes' if want_ok else 'refused'}")

    # As the real linkers make them: an arm64 program is signed, an x86_64 one is not (Apple's linker signs only arm64).
    fakes = {p: (fake_elf(cpu) if kind == "elf" else fake_macho(cpu, signed=cpu == ARM64_MACHO)) for p, (_, kind, cpu) in PLATFORMS.items()}
    tag = f"refs/tags/v{v}"
    with tempfile.TemporaryDirectory() as t:
        def build(folder, binaries=None, version_=v):
            d = os.path.join(t, folder)
            os.makedirs(d)
            for p, data in (binaries or fakes).items():
                b = os.path.join(t, f"{folder}-{p}.bin")
                with open(b, "wb") as f:
                    f.write(data)
                pack(p, b, d, version_)
            write_sums(d)
            return d

        good = build("good")
        expect(True, "the release tag and its 4 archives", check_problems(tag, good, v))
        expect(False, "a branch (main), with good files", check_problems("refs/heads/main", good, v))
        expect(False, "a branch named like the tag", check_problems(f"refs/heads/v{v}", good, v))
        expect(False, "a tag of another version", check_problems("refs/tags/v9.9.9", good, v))
        expect(False, "the tag without v", check_problems(f"refs/tags/{v}", good, v))
        expect(False, "an empty ref", check_problems("", good, v))
        expect(False, "a pre-release version", [p for p in [ref_problem("refs/tags/v0.2.0-alpha.1", "0.2.0-alpha.1")] if p])
        expect(False, "an empty version", [p for p in [ref_problem("refs/tags/v", "")] if p])
        expect(False, "no folder", check_problems(tag, os.path.join(t, "missing"), v))

        again = build("again")
        same = all(sha256(os.path.join(good, archive_name(v, p))) == sha256(os.path.join(again, archive_name(v, p))) for p in PLATFORMS)
        expect(True, "pack writes the same bytes twice", [] if same else ["the archives differ"])
        with tarfile.open(os.path.join(good, archive_name(v, "macos-arm64"))) as tar:
            bad = [m.name for m in tar.getmembers() if m.uid or m.gid or m.uname or m.gname or "/._" in m.name or m.pax_headers]
        expect(True, "owner 0, no AppleDouble file, no extended header", [f"entries {bad}"] if bad else [])

        d = build("no-linux-arm64", {p: b for p, b in fakes.items() if p != "linux-arm64"})
        expect(False, "an archive missing", check_problems(tag, d, v))
        d = build("extra")
        with open(os.path.join(d, "notes.txt"), "w") as f:
            f.write("x")
        expect(False, "an extra file", check_problems(tag, d, v))
        d = build("bad-sum")
        with open(os.path.join(d, SUMS), "r+") as f:
            s = f.read()
            f.seek(0)
            f.write(("0" if s[0] != "0" else "1") + s[1:])
        expect(False, "a wrong sum", check_problems(tag, d, v))
        d = build("short-sums")
        with open(os.path.join(d, SUMS)) as f:
            lines = f.read().splitlines()
        with open(os.path.join(d, SUMS), "w") as f:
            f.write("\n".join(lines[:-1]) + "\n")
        expect(False, "SHA256SUMS without a line", check_problems(tag, d, v))
        d = build("other-version", version_="9.9.9")
        expect(False, "the archives of another version", check_problems(tag, d, v))

        # A wrong binary: pack refuses it, and an archive made without pack is refused by check.
        def wrong(what, platform, data):
            b = os.path.join(t, "wrong.bin")
            with open(b, "wb") as f:
                f.write(data)
            r = subprocess.run([sys.executable, "-I", __file__, "pack", platform, b, os.path.join(t, "wrong-out")], capture_output=True, text=True)
            expect(False, f"pack: {what}", [r.stderr.strip()] if r.returncode else [])
            d = os.path.join(t, "wrong-" + re.sub(r"\W+", "-", what))
            os.makedirs(d)
            for p, data_ in fakes.items():
                name = archive_name(v, p)
                write_archive(os.path.join(d, name), name[:-7], [("LICENSE", license_bytes(), 0o644), ("README.md", readme(v, p), 0o644),
                                                                 ("magpie-server", data if p == platform else data_, 0o755)], 0)
            write_sums(d)
            expect(False, f"check: {what}", check_problems(tag, d, v))

        wrong("an x64 binary as linux-arm64", "linux-arm64", fakes["linux-x64"])
        wrong("a Mach-O binary as linux-x64", "linux-x64", fakes["macos-x64"])
        wrong("an arm64 binary as macos-x64", "macos-x64", fakes["macos-arm64"])
        wrong("a binary that needs glibc 2.28", "linux-x64", fake_elf(0x3E, b"GLIBC_2.28"))
        wrong("a binary with no glibc version (musl or static)", "linux-x64", fake_elf(0x3E, b"none"))
        wrong("a binary that was not stripped", "linux-arm64", fake_elf(0xB7, symtab=True))
        wrong("a binary that needs macOS 13.0", "macos-arm64", fake_macho(0x0100000C, (13, 0)))
        wrong("a binary without a code signature", "macos-arm64", fake_macho(0x0100000C, signed=False))
        expect(True, "an x86_64 macOS binary without a code signature, as Apple's linker makes it",
               binary_problems(fake_macho(0x01000007, signed=False), "macos-x64"))

        # The mark of a test feature: pack takes the file (it reads only the header), check refuses it.
        marked = fakes["linux-x64"] + b"magpiedb-built-with-test-feature:pieces-off-default"
        d = build("test-feature", dict(fakes, **{"linux-x64": marked}))
        expect(False, "a binary built with a test feature", check_problems(tag, d, v))

        # An archive with a fourth file, or the binary without its x bit.
        for what, files in [("an extra file in the archive", [("notes.txt", b"x", 0o644)]), ("the binary not executable", None)]:
            d = os.path.join(t, "layout-" + re.sub(r"\W+", "-", what))
            os.makedirs(d)
            for p, data in fakes.items():
                name = archive_name(v, p)
                fs = [("LICENSE", license_bytes(), 0o644), ("README.md", readme(v, p), 0o644), ("magpie-server", data, 0o755 if files else 0o644)]
                write_archive(os.path.join(d, name), name[:-7], fs + (files or []), 0)
            write_sums(d)
            expect(False, what, check_problems(tag, d, v))

    if fails:
        fail(f"SELF-TEST FAILED ({fails})")
    print("server-release: self-test of the archives passed")


def main(argv):
    cmd, args = (argv[0], argv[1:]) if argv else ("", [])
    if cmd == "version" and not args:
        print(version())
    elif cmd == "ref" and len(args) == 1:
        p = ref_problem(args[0], version())
        if p:
            fail(p)
        print(f"server-release: {args[0]} is the tag of magpie-server {version()}")
    elif cmd == "pack" and len(args) == 3:
        path = pack(args[0], args[1], args[2], version())
        print(f"server-release: {path} ({os.path.getsize(path):,} bytes, sha256 {sha256(path)})")
    elif cmd == "inspect" and len(args) == 1:
        problems = archive_problems(args[0], version())
        if problems:
            fail("\n  ".join(["refused:"] + problems))
        print(f"server-release: {args[0]}: the layout, the binary's platform, strip and system version, no test feature: ok")
    elif cmd == "sums" and len(args) == 1:
        names = write_sums(args[0])
        print(f"server-release: {os.path.join(args[0], SUMS)}: {len(names)} archives")
    elif cmd == "check" and len(args) == 2:
        v = version()
        problems = check_problems(args[0], args[1], v)
        if problems:
            fail("\n  ".join(["no upload:"] + problems))
        print(f"server-release: {args[0]}, magpie-server {v}: the 4 archives and {SUMS} in {args[1]} are right")
    elif cmd == "self-test" and not args:
        self_test()
    else:
        print(__doc__.split("\n\n")[1], file=sys.stderr)
        sys.exit(2)


if __name__ == "__main__":
    main(sys.argv[1:])
