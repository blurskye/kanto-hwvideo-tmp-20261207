"""Regression tests for the ownership guard; no Cargo or application execution."""
import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parents[1] / "check-frontend-boundaries.py"
spec = importlib.util.spec_from_file_location("frontend_boundary", SCRIPT)
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)


class FrontendBoundaryTest(unittest.TestCase):
    def test_desktop_and_mobile_are_guarded_as_client_only(self):
        for name in ("native/desktop", "native/mobile_bridge"):
            self.assertIn(f"frontends/{name}/Cargo.toml", gate.CLEAN)
            self.assertEqual(gate.SOURCE_SCAN[f"frontends/{name}/src"], gate.BACKEND)
            self.assertNotIn(f"frontends/{name}/Cargo.toml", gate.ENTRY)

    def test_dependency_aliases_and_target_build_deps_cannot_hide_backend(self):
        manifest = {
            "dependencies": {"hidden": {"package": "kanto-api"}},
            "dev-dependencies": {"kanto-client": {}},
            "target": {"cfg(unix)": {"build-dependencies": {
                "helper": {"package": "kanto-runtime"},
                "db": {"workspace": True},
            }}},
        }
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "Cargo.toml").write_text(
                '[workspace.dependencies.db]\npackage = "rusqlite"\nversion = "0.39"\n'
            )
            with patch.object(gate, "ROOT", root):
                self.assertEqual(
                    gate.direct_dependencies(manifest),
                    {"kanto-api", "kanto-client", "kanto-runtime", "rusqlite"},
                )
                self.assertEqual(
                    gate.direct_dependencies(manifest, production_only=True),
                    {"kanto-api", "kanto-runtime", "rusqlite"},
                )

    def scan_ingress(self, manifest):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            path = root / "backend/api/Cargo.toml"
            path.parent.mkdir(parents=True)
            path.write_text(manifest)
            with patch.object(gate, "ROOT", root):
                return gate.scan_ingress_manifest()

    def test_ingress_allows_client_contract_fixtures_only_in_dev(self):
        self.assertEqual(self.scan_ingress('[dev-dependencies]\nkanto-client = {}\nkanto-frontend-shared = {}\n'), [])
        for manifest in (
            '[dependencies]\nkanto-client = {}\n',
            '[target.\'cfg(unix)\'.dependencies]\ncaller = { package = "kanto-client" }\n',
            '[features]\nserver = ["kanto-client/native-client"]\n',
            '[features]\nserver = ["dep:kanto-client"]\n',
        ):
            with self.subTest(manifest=manifest):
                self.assertTrue(self.scan_ingress(manifest))

    def test_test_item_cannot_hide_following_production_client_import(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "backend/api/src/lib.rs"
            source.parent.mkdir(parents=True)
            source.write_text('#[cfg(test)]\nmod fixtures { use kanto_client::http; }\n')
            with patch.object(gate, "ROOT", root), patch.object(gate._db_guard, "ROOT", root):
                self.assertEqual(gate.scan_sources("backend/api/src", gate.FRONTEND, production_only=True), [])
                source.write_text(source.read_text() + 'use kanto_client::installation;\n')
                failures = gate.scan_sources("backend/api/src", gate.FRONTEND, production_only=True)
                self.assertEqual(len(failures), 1)
                self.assertIn("kanto-client", failures[0])

    def test_shared_leaf_manifest_cannot_alias_frontend_owner(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            path = root / "shared/platform/Cargo.toml"
            path.parent.mkdir(parents=True)
            path.write_text('[dependencies]\ncaller = { package = "kanto-client" }\n')
            with patch.object(gate, "ROOT", root):
                failures = gate.scan_manifest("shared/platform/Cargo.toml", gate.BACKEND | gate.FRONTEND)
                self.assertEqual(len(failures), 1)
                self.assertIn("kanto-client", failures[0])

    def test_shared_leaf_source_cannot_call_back_into_frontend(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "shared/platform/src/lib.rs"
            source.parent.mkdir(parents=True)
            source.write_text('pub use kanto_client::installation::Directory;\n')
            with patch.object(gate, "ROOT", root):
                failures = gate.scan_sources("shared/platform/src", gate.BACKEND | gate.FRONTEND)
                self.assertEqual(len(failures), 1)


if __name__ == "__main__":
    unittest.main()
