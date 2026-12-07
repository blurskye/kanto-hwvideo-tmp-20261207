#!/usr/bin/env python3
"""Lay out browser/ (cage, lib/, share/) or the desktop app's lib/ from Debian's
binaries and Kanto's own builds, then check it with check.py.

  assemble.py CONFIG.json OUT        (runtime.nix writes CONFIG.json)

Libraries: the closure of config["roots"] and of the programs' NEEDED, looked up
in Kanto's own builds first, then in Debian's library folders and the private ones
its libraries' RUNPATH names (libpulse's pulseaudio/). Each one is copied under its
soname and stripped: into lib/ with RUNPATH $ORIGIN, or into lib/newer-wins/
without RUNPATH when it is in config["newerWins"] (the daemon links the newer of
ours and the system's copy into the session's LD_LIBRARY_PATH). check.EXTERNAL
and config["external"] are the computer's own. Then config["fallback"], the
browser's software GL for a computer without any: libglvnd, Mesa's EGL and gbm and
its DRI driver, and what they need that is not placed yet, go to lib/fallback/
(RUNPATH $ORIGIN:$ORIGIN/..); only glibc is the computer's own there. The daemon
puts lib/fallback/ on a session's LD_LIBRARY_PATH only when the computer lacks EGL,
GLES or gbm (kanto-platform's software_gl). Every file gets a row in
runtime-dependencies.txt (path, component, version, SPDX, source URLs) and its
licence texts go to share/licenses/.
"""
import fnmatch
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import check  # noqa: E402

FIELDS = ("component", "version", "spdx", "urls", "licenses")


def origin(entry):
    return {field: entry[field] for field in FIELDS}


def inside(path, directory):
    return directory in pathlib.Path(path).parents


class Assembly:
    def __init__(self, config, out):
        self.config, self.out = config, out
        debian = pathlib.Path(config["debian"])
        self.root = pathlib.Path(os.path.realpath(debian / "root"))
        self.files = {}  # path in Debian's root -> binary package
        for line in (debian / "index/files.tsv").read_text(encoding="utf-8").splitlines():
            path, package = line.split("\t")[:2]
            self.files.setdefault(path, package)
        self.packages = {}
        for line in (debian / "index/packages.tsv").read_text(encoding="utf-8").splitlines():
            _, package, version, source, _, url = line.split("\t")
            self.packages[package] = {"version": version, "source": source, "url": url}
        self.external = check.EXTERNAL | set(config["external"])
        self.newer = set(config["newerWins"])
        self.placed = {}  # soname -> its file in OUT
        self.private = []  # Debian folders a found library's RUNPATH names, from its root
        self.rows = {}  # path in OUT -> origin
        self.problems = []

    def debian(self, package):
        if package not in self.packages:
            sys.exit(f"{package}: not in the pinned Debian packages")
        if package not in self.config["debianLicenses"]:
            sys.exit(f"{package}: no SPDX licence in compat/debian/licenses.json")
        info = self.packages[package]
        return {
            "component": info["source"],
            "version": info["version"],
            "spdx": self.config["debianLicenses"][package],
            "urls": [info["url"]],
            "licenses": [f"debian:{package}"],
        }

    def debian_file(self, path):
        """The real file behind a path in Debian's root, and its package."""
        real = pathlib.Path(os.path.realpath(path))
        if not inside(real, self.root) or not real.is_file():
            sys.exit(f"{path}: not a file in Debian's root")
        package = self.files.get("/" + real.relative_to(self.root).as_posix())
        if package is None:
            sys.exit(f"{real}: no package in Debian's file index")
        return real, self.debian(package)

    def find(self, soname):
        for own in self.config["ours"]:
            path = pathlib.Path(own["libdir"]) / soname
            if path.exists():
                return pathlib.Path(os.path.realpath(path)), origin(own)
        triple = self.config["triple"]
        for directory in (f"lib/{triple}", f"usr/lib/{triple}", "lib", "usr/lib", *self.private):
            path = self.root / directory / soname
            if path.exists():
                source, provenance = self.debian_file(path)
                for entry in (check.Elf(source).runpath or "").split(":"):
                    if entry.startswith("/") and entry.lstrip("/") not in self.private:
                        self.private.append(entry.lstrip("/"))
                return source, provenance
        sys.exit(f"{soname}: in neither Kanto's own builds nor Debian's")

    def run(self, *command):
        subprocess.run([str(part) for part in command], check=True)

    def place(self, source, target, provenance, runpath=None, elf=False, executable=False):
        destination = self.out / target
        if target in self.rows or destination.exists():
            sys.exit(f"{target}: placed twice")
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, destination)
        destination.chmod(0o644)
        if elf:
            tools = self.config["tools"]
            self.run(tools["strip"], "--strip-all", destination)
            if runpath:
                self.run(tools["patchelf"], "--set-rpath", runpath, destination)
            else:
                self.run(tools["patchelf"], "--remove-rpath", destination)
        destination.chmod(0o755 if executable else 0o644)
        self.rows[target] = provenance
        return destination

    def libraries(self):
        queue = list(self.config["roots"])
        for program in self.config["programs"]:
            if "debian" in program:
                source, provenance = self.debian_file(self.root / program["debian"].lstrip("/"))
            else:
                source, provenance = pathlib.Path(program["source"]), origin(program)
                provenance["urls"] = provenance["urls"] + [
                    self.packages[reference[len("debian:"):]]["url"]
                    for reference in provenance["licenses"]
                    if reference.startswith("debian:")
                ]
            placed = self.place(
                source, program["target"], provenance, program["runpath"], elf=True,
                executable=program.get("executable", False),
            )
            queue.extend(check.Elf(placed).needed)
        self.closure(queue, "lib", "$ORIGIN", self.external)

    def closure(self, queue, folder, runpath, external):
        """Places every soname of QUEUE's closure that is not placed yet and not in
        EXTERNAL: a newer-wins one into lib/newer-wins/ without RUNPATH, the rest into
        FOLDER with RUNPATH."""
        while queue:
            soname = queue.pop(0)
            if soname in self.placed or soname in external:
                continue
            source, provenance = self.find(soname)
            newer = soname in self.newer
            target = f"lib/newer-wins/{soname}" if newer else f"{folder}/{soname}"
            self.placed[soname] = self.place(source, target, provenance, None if newer else runpath, elf=True)
            elf = check.Elf(self.placed[soname])
            if elf.soname != soname:
                self.problems.append(f"{target}: DT_SONAME is {elf.soname}")
            queue.extend(elf.needed)

    def fallback(self):
        item = self.config["fallback"]
        if not item:
            return
        queue = list(item["roots"])
        for entry in item["files"]:
            source, provenance = self.debian_file(self.root / entry["debian"].lstrip("/"))
            elf = check.is_elf(source)
            placed = self.place(source, entry["target"], provenance, entry.get("runpath"), elf=elf)
            if elf:
                queue.extend(check.Elf(placed).needed)
        self.closure(queue, "lib/fallback", "$ORIGIN:$ORIGIN/..", check.GLIBC)

    def check_newer_wins(self):
        # Without the picker, ld.so takes the system's copy of a newer-wins
        # soname, so the set must be closed (L-newer-wins.md).
        for soname in sorted(self.newer & self.placed.keys()):
            for needed in check.Elf(self.placed[soname]).needed:
                if needed not in self.newer and needed not in self.external:
                    self.problems.append(f"lib/newer-wins/{soname}: needs {needed}, outside newer-wins/")
        unused = sorted(self.newer - self.placed.keys())
        if unused:
            print(f"newer-wins sonames nothing here needs (not shipped): {' '.join(unused)}", file=sys.stderr)

    def data(self):
        for item in self.config["data"]:
            base = pathlib.Path(os.path.realpath(self.root / item["debian"].lstrip("/")))
            for directory, _, names in os.walk(base):
                for name in sorted(names):
                    path = pathlib.Path(directory) / name
                    relative = path.relative_to(base).as_posix()
                    if any(fnmatch.fnmatch(relative, pattern) for pattern in item.get("exclude", [])):
                        continue
                    real = pathlib.Path(os.path.realpath(path))
                    if not inside(real, base) or not real.is_file():
                        continue  # xkb-data's compiled -> /var/lib/xkb
                    source, provenance = self.debian_file(path)
                    self.place(source, f"{item['target']}/{relative}", provenance)

    def schemas(self):
        item = self.config["schemas"]
        if not item:
            return
        sources = sorted(
            path for path, package in self.files.items()
            if package == item["package"] and path.endswith(".gschema.xml")
        )
        if not sources:
            sys.exit(f"{item['package']}: no GSettings schemas")
        target = self.out / item["target"]
        target.mkdir(parents=True)
        with tempfile.TemporaryDirectory() as work:
            for path in sources:
                shutil.copyfile(self.root / path.lstrip("/"), pathlib.Path(work) / pathlib.Path(path).name)
            self.run(self.config["tools"]["compileSchemas"], "--strict", f"--targetdir={target}", work)
        self.rows[f"{item['target']}/gschemas.compiled"] = self.debian(item["package"])

    def templates(self):
        for item in self.config["templates"]:
            self.place(item["source"], item["target"], origin(item))
        for item in self.config["rows"]:
            self.rows[item["path"]] = origin(item)

    def copy_license(self, source, destination):
        if destination.exists():
            if destination.read_bytes() != source.read_bytes():
                sys.exit(f"{destination}: two different texts")
            return
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, destination)
        destination.chmod(0o644)

    def licenses(self):
        licenses = self.out / "share/licenses"
        references = sorted({reference for provenance in self.rows.values() for reference in provenance["licenses"]})
        for reference in references:
            if reference.startswith("debian:"):
                package = reference[len("debian:"):]
                text = pathlib.Path(os.path.realpath(self.root / "usr/share/doc" / package / "copyright"))
                if not inside(text, self.root) or not text.is_file():
                    sys.exit(f"{package}: no copyright file in Debian's root")
                self.copy_license(text, licenses / self.packages[package]["source"] / "copyright")
            else:
                directory = pathlib.Path(reference)
                files = sorted(path for path in directory.iterdir() if path.is_file())
                if not files:
                    sys.exit(f"{reference}: no licence texts")
                for path in files:
                    self.copy_license(path, licenses / directory.name / path.name)

    def write_rows(self):
        lines = ["# path\tcomponent\tversion\tSPDX\tsource URLs (space-separated)"]
        for path in sorted(self.rows):
            provenance = self.rows[path]
            lines.append("\t".join([
                path, provenance["component"], provenance["version"], provenance["spdx"], " ".join(provenance["urls"]),
            ]))
        (self.out / check.ROWS).write_text("\n".join(lines) + "\n", encoding="utf-8")


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    config = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
    out = pathlib.Path(sys.argv[2])
    out.mkdir(parents=True)
    assembly = Assembly(config, out)
    assembly.libraries()
    assembly.fallback()
    assembly.check_newer_wins()
    assembly.data()
    assembly.schemas()
    assembly.templates()
    assembly.licenses()
    assembly.write_rows()
    problems, count = check.check_tree(
        out, config["machine"], config["loader"], config["search"], assembly.external,
        rows=True, allow_missing=[item["path"] for item in config["rows"]],
    )
    problems = assembly.problems + problems
    for problem in problems:
        print(problem, file=sys.stderr)
    if problems:
        sys.exit(f"{config['kind']} runtime: {len(problems)} problems")
    print(f"{config['kind']} runtime: {count} files", file=sys.stderr)


if __name__ == "__main__":
    main()
