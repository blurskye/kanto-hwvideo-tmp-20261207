"""Regression probes for the source guard; no application/build/network use."""
import importlib.util
from pathlib import Path
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "check-access-protocol.py"
spec = importlib.util.spec_from_file_location("access_protocol", SCRIPT)
gate = importlib.util.module_from_spec(spec)
sys.path.insert(0, str(SCRIPT.parent))
try:
    spec.loader.exec_module(gate)
finally:
    sys.path.pop(0)


class AccessProtocolGuardTest(unittest.TestCase):
    def fixture(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        paths = {
            "shared/contracts/src/daemon.rs", "shared/contracts/src/runs.rs",
            "frontends/client/src/local.rs", "backend/api/src/application_rpc.rs",
            "backend/api/src/host.rs", "backend/daemon/src/installation/package.rs",
            "frontends/cli/src/app.rs", "frontends/cli/src/tui.rs",
        }
        for api, _, client in gate.ROUTES.values():
            paths.update((api, client))
        for path in paths:
            target = root / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text((gate.ROOT / path).read_text())
        return root

    def mutate(self, path, before, after):
        root = self.fixture()
        target = root / path
        text = target.read_text()
        self.assertIn(before, text)
        target.write_text(text.replace(before, after))
        return gate.check_sources(root)

    def test_current_exact_routes_and_versions_hold(self):
        self.assertEqual(gate.check_sources(self.fixture()), [])

    def test_old_server_path_or_client_fallback_is_refused(self):
        contracts = (gate.ROOT / "shared/contracts/src/daemon.rs").read_text()
        for name, (api, handler, client) in gate.ROUTES.items():
            route = contracts.split(f'pub const {name}: &str = "', 1)[1].split('"', 1)[0]
            with self.subTest(route=route):
                if name == "SUBMIT_COMPOSER":
                    errors = self.mutate(
                        "backend/api/src/host.rs",
                        "kanto_contracts::daemon::admission::SUBMIT_COMPOSER,",
                        '"/api/retired",',
                    )
                else:
                    errors = self.mutate(api, route, "/api/retired")
                self.assertIn(f"{api}: {handler} must register only {route}", errors)
                root = self.fixture()
                path = root / client
                path.write_text(path.read_text() + '\nconst LEGACY: &str = "/api/agent/run/start";\n')
                self.assertIn(f"{client}: legacy mutation URL/fallback present", gate.check_sources(root))

    def test_composer_cannot_also_be_registered_via_attribute(self):
        api, handler, _ = gate.ROUTES["SUBMIT_COMPOSER"]
        root = self.fixture()
        contracts = (root / "shared/contracts/src/daemon.rs").read_text()
        route = contracts.split('pub const SUBMIT_COMPOSER: &str = "', 1)[1].split('"', 1)[0]
        target = root / api
        target.write_text(target.read_text() + f'\n#[post("{route}")]\npub async fn {handler}() {{}}\n')
        self.assertEqual(gate.check_sources(root), [f"{api}: {handler} must register only {route}"])

    def test_scope_omission_cannot_be_defaulted_or_optional(self):
        field = "pub access_scope: access::AccessScope,"
        self.assertTrue(self.mutate("shared/contracts/src/runs.rs", field, "#[serde(default)]\n    " + field))
        self.assertTrue(self.mutate("shared/contracts/src/runs.rs", field, "pub access_scope: Option<access::AccessScope>,"))

    def test_exact_attach_version_cannot_drift(self):
        self.assertTrue(self.mutate("frontends/client/src/local.rs", "ready.api_version == API_VERSION", "ready.api_version <= API_VERSION"))
        self.assertTrue(self.mutate("shared/contracts/src/daemon.rs", "pub const API_VERSION: u32", "pub const OTHER_VERSION: u32"))

    def test_a_second_legacy_registration_is_refused(self):
        root = self.fixture()
        source = Path("backend/api/src/legacy.rs")
        for legacy in gate.LEGACY:
            with self.subTest(legacy=legacy):
                (root / source).write_text(
                    f'#[post("{legacy}")]\npub async fn legacy() {{}}\n'
                )
                self.assertEqual(gate.check_sources(root), [
                    f"{source}: legacy admission execution registration",
                ])


if __name__ == "__main__":
    unittest.main()
