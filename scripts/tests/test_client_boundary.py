"""Exercise the gate itself without invoking Cargo or a running application."""

import os
from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "check-client-boundary.sh"


class ClientBoundaryTest(unittest.TestCase):
    def check_graph(self, graph, exit_code=0, client="browser"):
        with tempfile.TemporaryDirectory(prefix="kanto-boundary-") as directory:
            cargo = Path(directory) / "cargo"
            cargo.write_text(
                '#!/bin/sh\nprintf "%s\\n" "$@" > "$TEST_CARGO_ARGS"\n'
                'printf "%s\\n" "$TEST_CARGO_GRAPH"\nexit "$TEST_CARGO_STATUS"\n'
            )
            cargo.chmod(0o700)
            arguments = Path(directory) / "arguments"
            result = subprocess.run(
                ["bash", str(SCRIPT), client],
                env={
                    **os.environ,
                    "PATH": directory + os.pathsep + os.environ["PATH"],
                    "TEST_CARGO_GRAPH": graph,
                    "TEST_CARGO_STATUS": str(exit_code),
                    "TEST_CARGO_ARGS": str(arguments),
                },
                capture_output=True,
                text=True,
                check=False,
            )
            result.cargo_args = arguments.read_text().splitlines() if arguments.exists() else []
            return result

    def test_accepts_browser_only_dependencies(self):
        result = self.check_graph("kanto-web v0.1.0\nkanto-client v0.1.0\nserde v1.0.228")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("is free of", result.stdout)
        edges = result.cargo_args.index("--edges")
        self.assertEqual(result.cargo_args[edges + 1], "normal,build,dev")

    def test_empty_or_unrelated_output_is_not_graph_evidence(self):
        for client in ("browser", "terminal", "native-desktop", "flutter-bridge"):
            for graph in ("", "serde v1.0.228", "kanto-client v0.1.0"):
                with self.subTest(client=client, graph=graph):
                    result = self.check_graph(graph, client=client)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("missing the selected package", result.stderr)
                    self.assertNotIn("is free of", result.stdout)

    def test_rejects_backend_dependencies(self):
        for crate in (
            "kanto-runtime", "kanto-daemon", "kanto-iroh-transport", "iroh", "iroh-tickets",
            "quinn-proto", "noq", "sqlx-core", "rusqlite", "libsqlite3-sys",
            "fastembed", "ort-sys", "qdrant-edge", "wasmi", "wasmi_core",
        ):
            with self.subTest(crate=crate):
                result = self.check_graph(f"kanto-web v0.1.0\n{crate} v1.0.0 (*)")
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(crate, result.stderr)
                self.assertNotIn("is free of", result.stdout)

    def test_browser_rejects_native_renderers(self):
        for crate in ("dioxus-native", "dioxus-native-dom", "blitz-dom", "blitz-paint",
                      "blitz-shell", "wgpu", "wgpu-core", "wgpu-hal", "vello", "vello_cpu",
                      "winit", "dioxus-desktop", "wry", "webkit2gtk", "javascriptcore-rs",
                      "webview2-com"):
            with self.subTest(crate=crate):
                result = self.check_graph(f"kanto-web v0.1.0\n{crate} v1.0.0")
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(crate, result.stderr)

    def test_cargo_failure_is_not_reported_as_success(self):
        for client in ("browser", "terminal", "native-desktop", "flutter-bridge"):
            for partial_graph in ("", "serde v1.0.228"):
                with self.subTest(client=client, partial_graph=partial_graph):
                    result = self.check_graph(partial_graph, exit_code=42, client=client)
                    self.assertEqual(result.returncode, 42)
                    self.assertNotIn("is free of", result.stdout)

    def test_native_clients_reject_execution_and_storage(self):
        for client, package in (
            ("native-desktop", "kanto-desktop-native"),
            ("flutter-bridge", "kanto-mobile-bridge"),
        ):
            graph = f"{package} v0.1.0"
            self.assertEqual(self.check_graph(graph, client=client).returncode, 0)
            for crate in ("kanto-api", "kanto-runtime", "kanto-daemon", "sqlx", "sqlx-core",
                          "rusqlite", "libsqlite3-sys", "fastembed", "ort", "qdrant-edge",
                          "wasmi", "wasmi_core"):
                with self.subTest(client=client, crate=crate):
                    result = self.check_graph(graph + f"\n{crate} v1.0.0", client=client)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(crate, result.stderr)

    def test_native_clients_select_their_package_and_target(self):
        for client, package, target in (
            ("native-desktop", "kanto-desktop-native", "x86_64-unknown-linux-gnu"),
            ("flutter-bridge", "kanto-mobile-bridge", "aarch64-linux-android"),
        ):
            with self.subTest(client=client):
                result = self.check_graph(f"{package} v0.1.0", client=client)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.cargo_args, [
                    "tree", "--locked", "--offline", "-p", package, "--target", target,
                    "--no-default-features",
                    "--edges", "normal,build", "--prefix", "none", "--format", "{p}",
                ])

    def test_terminal_is_a_client_without_renderer_or_host(self):
        good = self.check_graph("kanto-cli v0.1.0\nkanto-client v0.1.0", client="terminal")
        self.assertEqual(good.returncode, 0, good.stderr)
        self.assertNotIn("--features", good.cargo_args)
        for crate in ("kanto-runtime", "kanto-daemon", "sqlx", "ort", "iroh", "blitz-dom", "dioxus-native", "wgpu", "wry"):
            with self.subTest(crate=crate):
                self.assertNotEqual(self.check_graph(f"{crate} v1.0.0", client="terminal").returncode, 0)

    def test_unknown_client_fails(self):
        self.assertEqual(self.check_graph("", client="unknown").returncode, 2)


if __name__ == "__main__":
    unittest.main()
