"""Checks package_libraries.py's rules for search paths and newer-wins/, with the ELF
facts given by the test instead of read by readelf."""
import importlib.util
from pathlib import Path
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "package_libraries.py"
spec = importlib.util.spec_from_file_location("package_libraries", SCRIPT)
libraries = importlib.util.module_from_spec(spec)
spec.loader.exec_module(libraries)

LOADER = "/lib64/ld-linux-x86-64.so.2"


def facts(needed=(), search=(), soname=None, interpreter=None):
    return {"machine": "x86_64", "interpreter": interpreter, "soname": soname,
            "needed": list(needed), "search": list(search), "versions": {}}


# A daemon package with the browser beside it, as L lays it out.
PACKAGE = {
    "kanto-daemon": facts(["libonnxruntime.so.1", "libc.so.6"], ["$ORIGIN/lib"],
                          interpreter=LOADER),
    "lib/libonnxruntime.so.1": facts(["libc.so.6"], soname="libonnxruntime.so.1"),
    "browser/agentfox": facts(["libc.so.6"], ["$ORIGIN/lib"], interpreter=LOADER),
    "browser/cage": facts(["libdrm.so.2", "libEGL.so.1", "libgbm.so.1", "libc.so.6"],
                          interpreter=LOADER),
    "browser/engine/libxul.so": facts(["libmozgtk.so", "libgtk-3.so.0", "libX11.so.6"],
                                      ["$ORIGIN", "$ORIGIN/../lib"], soname="libxul.so"),
    "browser/engine/libmozgtk.so": facts([], ["$ORIGIN", "$ORIGIN/../lib"],
                                         soname="libmozgtk.so"),
    "browser/lib/libgtk-3.so.0": facts(["libwayland-client.so.0", "libX11.so.6"], ["$ORIGIN"],
                                       soname="libgtk-3.so.0"),
    "browser/lib/newer-wins/libwayland-client.so.0": facts(
        ["libffi.so.7"], ["$ORIGIN"], soname="libwayland-client.so.0"),
    "browser/lib/newer-wins/libffi.so.7": facts(soname="libffi.so.7"),
    "browser/lib/newer-wins/libX11.so.6": facts(soname="libX11.so.6"),
    "browser/lib/newer-wins/libdrm.so.2": facts(soname="libdrm.so.2"),
}


class PackageLibrariesTest(unittest.TestCase):
    def check(self, files):
        with tempfile.TemporaryDirectory(prefix="kanto-libraries-") as directory:
            root = Path(directory).resolve()
            for name in files:
                (root / name).parent.mkdir(parents=True, exist_ok=True)
                (root / name).write_bytes(b"")
            stubs = (libraries.elf_facts, libraries.mentions_store)
            libraries.elf_facts = lambda path, readelf="readelf": files[
                str(Path(path).relative_to(root))]
            libraries.mentions_store = lambda path: False
            try:
                return libraries.check(root)
            finally:
                libraries.elf_facts, libraries.mentions_store = stubs

    def test_each_needed_library_is_reached_from_where_it_loads(self):
        problems, lines, machine = self.check(PACKAGE)
        self.assertEqual(problems, [])
        self.assertEqual(machine, "x86_64")
        self.assertEqual(len(lines), len(PACKAGE))

    def test_newer_wins_is_reached_only_through_a_starts_links(self):
        package = dict(PACKAGE)
        package["browser/agentfox"] = facts(["libc.so.6"], ["$ORIGIN/lib/newer-wins"],
                                            interpreter=LOADER)
        package["browser/lib/newer-wins/libdrm.so.2"] = facts(soname="libdrm.so.3")
        package["browser/lib/newer-wins/old/libz.so.1"] = facts(soname="libz.so.1")
        # The daemon is not a browser process: browser/lib is not its to search.
        package["kanto-daemon"] = facts(["libgtk-3.so.0"], ["$ORIGIN/lib"], interpreter=LOADER)
        problems, _, _ = self.check(package)
        self.assertEqual(problems, [
            "browser/agentfox: searches $ORIGIN/lib/newer-wins; only a start's own links may "
            "lead to newer-wins/",
            "browser/lib/newer-wins/libdrm.so.2: a newer-wins library must be named by its "
            "soname (libdrm.so.3)",
            "browser/lib/newer-wins/old/libz.so.1: newer-wins/ holds only libraries, no folders",
            "kanto-daemon: needs libgtk-3.so.0, which is neither on its search path nor the "
            "OS's or the GPU driver's",
        ])

    def test_search_paths_stay_inside_the_package(self):
        package = dict(PACKAGE)
        package["browser/cage"] = facts(["libdrm.so.2"], ["/usr/lib", "$ORIGIN/../.."],
                                        interpreter="/nix/store/x-glibc/lib/ld-linux-x86-64.so.2")
        problems, _, _ = self.check(package)
        self.assertEqual(problems, [
            f"browser/cage: loader /nix/store/x-glibc/lib/ld-linux-x86-64.so.2, not {LOADER}",
            "browser/cage: searches /usr/lib, outside the package",
            "browser/cage: searches $ORIGIN/../.., outside the package",
        ])


if __name__ == "__main__":
    unittest.main()
