"""Package and installation regression checks, not Cargo resolution proof."""
import importlib.util
import os
from pathlib import Path
import tempfile
import tomllib
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]


def manifest(path):
    return tomllib.loads((ROOT / path / "Cargo.toml").read_text())


def names(document):
    found = set()
    for owner in (document, *document.get("target", {}).values()):
        for section in ("dependencies", "dev-dependencies", "build-dependencies"):
            for name, value in owner.get(section, {}).items():
                found.add(value.get("package", name) if isinstance(value, dict) else name)
    return found


class PackageFeaturesTest(unittest.TestCase):
    def test_workspace_lock_direct_edges_match_manifests(self):
        workspace = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]
        locked = {package["name"]: package for package in tomllib.loads((ROOT / "Cargo.lock").read_text())["package"]}
        for member in workspace["members"]:
            document = manifest(member)
            name = document["package"]["name"]
            with self.subTest(package=name):
                actual = {edge.split()[0] for edge in locked[name].get("dependencies", [])}
                self.assertEqual(actual, names(document))

    def test_client_transport_features_keep_runtime_and_renderer_out_of_production_edges(self):
        document = manifest("frontends/client")
        production = dict(document)
        production.pop("dev-dependencies", None)
        self.assertTrue({"kanto-api", "kanto-runtime", "kanto-daemon", "sqlx", "dioxus"}.isdisjoint(names(production)))
        features = document["features"]
        self.assertEqual(features["default"], [])
        self.assertCountEqual(
            features["in-process-client"],
            ["dep:futures-channel", "dep:futures-util"],
        )
        self.assertIn("url", document["dependencies"])
        self.assertFalse(document["dependencies"]["url"].get("optional", False))
        self.assertIn("native-client", features["local-client"])
        self.assertIn("native-files", features["local-client"])
        self.assertIn("dep:kanto-iroh-transport", features["iroh-client"])
        self.assertTrue({"dep:reqwest", "dep:kanto-platform", "dep:kanto-iroh-transport"}.isdisjoint(features["browser-client"]))
        source = (ROOT / "frontends/client/src/lib.rs").read_text()
        self.assertIn('#[cfg(all(feature = "browser-client", target_arch = "wasm32"))]\npub mod browser;', source)
        self.assertIn('#[cfg(all(feature = "native-client", not(target_arch = "wasm32")))]\npub mod http;', source)
        self.assertIn('#[cfg(all(any(unix, windows), feature = "local-client"))]\npub mod local;', source)

    def test_ingress_client_edge_is_only_for_iroh_and_fixtures(self):
        document = manifest("backend/api")
        removed = {"fastembed", "qdrant-edge", "rusqlite", "wasmi", "rustls", "webpki-roots", "tokio-tungstenite", "futures-timer"}
        self.assertTrue(removed.isdisjoint(document["dependencies"]))
        client = document["dependencies"]["kanto-client"]
        self.assertTrue(client["optional"])
        self.assertEqual(client["features"], ["iroh-client"])
        # Browser machine management may connect as an Iroh client. The ordinary
        # ingress and the empty fixture feature must not activate that edge.
        features = document["features"]
        self.assertNotIn("kanto-client", features)
        self.assertIn("dep:kanto-client", features["iroh"])
        for feature, enabled in features.items():
            if feature != "iroh":
                self.assertTrue(
                    {"iroh", "dep:kanto-client"}.isdisjoint(enabled)
                    and not any(edge.startswith(("kanto-client/", "kanto-client?/")) for edge in enabled),
                    f"{feature} must not enable the Iroh client edge",
                )
        self.assertNotIn("kanto-frontend-shared", document["dependencies"])
        self.assertIn("kanto-client", document["dev-dependencies"])
        self.assertIn("kanto-frontend-shared", document["dev-dependencies"])
        for retired in ("local-client", "native-files", "browser-client", "iroh-client", "wasmi"):
            self.assertNotIn(retired, document["features"])
        # The empty fixture feature must not forward any client dependencies.
        self.assertEqual(document["features"].get("native-client", []), [])

    def test_installation_has_one_real_neutral_owner(self):
        self.assertTrue((ROOT / "shared/platform/src/installation.rs").is_file())
        self.assertTrue((ROOT / "shared/platform/src/paths.rs").is_file())
        self.assertFalse((ROOT / "frontends/client/src/installation.rs").exists())
        self.assertFalse((ROOT / "frontends/client/src/paths.rs").exists())
        source = (ROOT / "frontends/client/src/local.rs").read_text()
        self.assertIn("use kanto_platform::installation as files;", source)
        self.assertIn("pub use kanto_platform::paths::default_data_dir;", source)
        self.assertIn("installation", manifest("shared/platform")["features"])

        # The user installer is a Linux script.
        if os.name != "posix":
            return
        spec = importlib.util.spec_from_file_location(
            "install_user_daemon", ROOT / "scripts/install-user-daemon.py"
        )
        installer = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(installer)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            home = root / "home/user"
            home.mkdir(parents=True)
            for xdg in ({}, {"XDG_DATA_HOME": ""}, {"XDG_DATA_HOME": "share"}):
                env = {"HOME": f"{root}/home/./user", **xdg}
                with patch.dict(os.environ, env, clear=True):
                    _, _, data = installer.data_paths()
                    self.assertEqual(str(data), str(home / ".local/share/kanto"))

    def test_ssr_is_explicit_and_browser_adapter_is_not_in_process(self):
        ui = manifest("frontends/graphical/shared")
        self.assertNotIn("in-process-client", ui["dependencies"]["kanto-client"].get("features", []))
        browser = ui["target"]['cfg(target_arch = "wasm32")']["dependencies"]["kanto-client"]
        self.assertEqual(browser["features"], ["browser-client"])
        self.assertNotIn("iroh", ui["features"])
        self.assertIn("kanto-client/in-process-client", ui["features"]["server"])
        web = manifest("frontends/graphical/web")
        self.assertIn("kanto-ui/server", web["features"]["server"])
        self.assertNotIn("kanto-ui/iroh", web["features"]["server"])


if __name__ == "__main__":
    unittest.main()
