"""Checks the structural package-layout gate, not application behavior."""
import importlib.util
from pathlib import Path
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "check-package-layout.py"
spec = importlib.util.spec_from_file_location("package_layout", SCRIPT)
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)


class PackageLayoutTest(unittest.TestCase):
    def test_current_workspace_layout_resolves(self):
        errors, counts = gate.check(gate.ROOT)
        self.assertEqual(errors, [])
        members = gate.load(gate.ROOT / "Cargo.toml")["workspace"]["members"]
        self.assertEqual(counts["manifests"], len(members))
        self.assertGreaterEqual(counts["dioxus_configs"], 1)

    def test_member_build_script_and_source_paths(self):
        with tempfile.TemporaryDirectory(prefix="kanto-layout-") as directory:
            root = Path(directory)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["moved/pkg"]\n')
            pkg = root / "moved/pkg"
            (pkg / "src").mkdir(parents=True)
            (pkg / "Cargo.toml").write_text(
                '[package]\nname = "kanto-fixture"\nversion = "0.1.0"\nedition = "2021"\n'
                'build = "../../scripts/build.rs"\n')
            (pkg / "src/lib.rs").write_text(
                'const CSS: &str = include_str!("assets/sheet.css");\n'
                'const RAW: &str = r#include_str!(r#"assets/raw.css"#);\n'
                'const LOCAL: Asset = asset!("./local.svg");\n'
                'const CRATE: Asset = asset!("/crate.svg");\n'
                'const MISSING_LOCAL: Asset = asset!("./wrong.svg");\n')
            (pkg / "src/local.svg").touch()
            (pkg / "crate.svg").touch()
            (pkg / "wrong.svg").touch()
            errors, counts = gate.check(root)
            self.assertEqual(counts["asset_inputs"], 3)
            self.assertEqual(len(errors), 4, errors)
            self.assertTrue(any("build script" in error for error in errors), errors)
            self.assertTrue(any("include input assets/sheet.css" in error for error in errors), errors)
            self.assertTrue(any("include input assets/raw.css" in error for error in errors), errors)
            self.assertTrue(any("asset input ./wrong.svg" in error for error in errors), errors)

    def test_stale_workspace_dependency_path_is_reported(self):
        with tempfile.TemporaryDirectory(prefix="kanto-layout-") as directory:
            root = Path(directory)
            (root / "Cargo.toml").write_text(
                '[workspace]\nmembers = ["frontends/client"]\n'
                '[workspace.dependencies]\nkanto-contracts = { path = "packages/contracts" }\n')
            client = root / "frontends/client"
            client.mkdir(parents=True)
            (client / "Cargo.toml").write_text('[package]\nname = "kanto-client"\nversion = "0.1.0"\n')
            errors, _ = gate.check(root)
            self.assertEqual(len(errors), 1, errors)
            self.assertIn("packages/contracts", errors[0])

    def test_removed_blitz_renderer_is_absent(self):
        root = gate.ROOT
        forbidden = ("dioxus-native", "dioxus-native-dom", "blitz-dom", "blitz-paint",
                     "blitz-shell", "kanto-ui/native-daemon", 'feature = "native"')
        for manifest in (root / "Cargo.toml", root / "frontends/graphical/shared/Cargo.toml",
                         root / "frontends/graphical/web/Cargo.toml"):
            text = manifest.read_text()
            for name in forbidden:
                self.assertNotIn(name, text, f"{manifest} reintroduces {name}")
        for directory in ("vendor/blitz-dom", "vendor/blitz-paint", "vendor/blitz-shell",
                          "vendor/dioxus-native-dom"):
            self.assertFalse((root / directory).exists(), f"{directory} must stay removed")
        text = (root / "frontends/graphical/web/src/main.rs").read_text()
        self.assertNotIn("dioxus_native", text)
        self.assertNotIn("--renderer native", text)


if __name__ == "__main__":
    unittest.main()
