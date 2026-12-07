"""Exercise the R1 workspace database-boundary guard against synthetic trees."""

import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

GUARD = Path(__file__).resolve().parents[1] / "check-db-boundary.py"

API_MANIFEST = """[package]
name = "kanto-api"

[dependencies]
anyhow = "1"

[dev-dependencies]
sqlx = "0.8"
kanto-runtime = { path = "../runtime", features = ["test-support"] }

[features]
server = ["dep:anyhow"]
"""

RUNTIME_MANIFEST = """[package]
name = "kanto-runtime"

[dependencies]
anyhow = "1"

[features]
test-support = []
"""

DB_MODULE = """mod connection;
#[cfg(any(test, feature = "test-support"))]
pub mod queries;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) mod queries;
pub use connection::Database;
"""

DB_MODULE_UNGUARDED = """mod connection;
pub mod queries;
pub use connection::Database;
"""

MANIFEST_WITH_PROD_SQLX = """[package]
name = "kanto-api"

[dependencies]
sqlx = { version = "0.8", optional = true }

[dev-dependencies]
sqlx = "0.8"
kanto-runtime = { path = "../runtime", features = ["test-support"] }

[features]
server = ["dep:sqlx"]
"""

MANIFEST_WITH_PROD_TEST_SUPPORT = """[package]
name = "kanto-api"

[dependencies]
anyhow = "1"
kanto-runtime = { path = "../runtime", features = ["test-support"] }

[dev-dependencies]
sqlx = "0.8"
kanto-runtime = { path = "../runtime", features = ["test-support"] }

[features]
server = ["dep:anyhow"]
"""


class DbBoundaryTest(unittest.TestCase):
    def run_guard(self, files, api_manifest=API_MANIFEST, db_module=DB_MODULE):
        with tempfile.TemporaryDirectory(prefix="kanto-db-boundary-") as directory:
            root = Path(directory)
            (root / "backend/api/src").mkdir(parents=True)
            (root / "backend/runtime/src/storage/db").mkdir(parents=True)
            (root / "backend/api/Cargo.toml").write_text(api_manifest)
            (root / "backend/runtime/Cargo.toml").write_text(RUNTIME_MANIFEST)
            (root / "backend/runtime/src/storage/db/mod.rs").write_text(db_module)
            for name, body in files.items():
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(body)
            scripts = root / "scripts"
            scripts.mkdir()
            shutil.copy2(GUARD, scripts / "check-db-boundary.py")
            return subprocess.run(
                [sys.executable, "-B", str(scripts / "check-db-boundary.py")],
                capture_output=True,
                text=True,
                check=False,
            )

    def test_accepts_domain_calls_and_test_only_sql(self):
        result = self.run_guard(
            {
                "backend/api/src/lib.rs": (
                    "pub mod store;\n"
                    "#[cfg(test)]\nmod tests {\n"
                    "    async fn seed() { sqlx::query(\"select 1\"); }\n"
                    "}\n"
                ),
                "backend/api/src/store.rs": (
                    "pub async fn list(db: &Database) -> Result<()> {\n"
                    "    kanto_runtime::conversations::service::list_chats(db).await\n"
                    "}\n"
                ),
                "backend/api/src/fixtures_tests.rs": "async fn seed() { sqlx::query(\"select 1\"); }\n",
                "backend/runtime/src/conversations/service.rs": (
                    "use crate::storage::db::queries::conversations;\n"
                    "pub async fn list(db: &Database) { conversations::list_chats(db).await; }\n"
                ),
            },
            api_manifest=API_MANIFEST.replace(
                'server = ["dep:anyhow"]', 'server = ["dep:anyhow", "helper/test-support"]'
            ) + """
[target.'cfg(unix)'.build-dependencies]
helper = { package = "other-helper", version = "1", features = ["test-support"] }
""",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("fixtures and raw handles are test-support only", result.stdout)

    def test_rejects_production_sqlx(self):
        result = self.run_guard(
            {"backend/api/src/lib.rs": "fn broken() { sqlx::query(\"select 1\"); }\n"}
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("production code uses", result.stderr)

    def test_rejects_runtime_domain_sqlx(self):
        result = self.run_guard(
            {"backend/runtime/src/conversations/service.rs": "fn broken() { sqlx::query(\"select 1\"); }\n"}
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("production code uses", result.stderr)

    def test_rejects_ingress_query_module_access(self):
        result = self.run_guard(
            {
                "backend/api/src/lib.rs": (
                    "use kanto_runtime::storage::db::queries::conversations;\n"
                    "async fn broken() { conversations::list_chats(&db).await; }\n"
                )
            }
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("storage::db::queries", result.stderr)

    def test_rejects_unguarded_query_modules(self):
        result = self.run_guard(
            {"backend/api/src/lib.rs": "pub fn ok() {}\n"},
            db_module=DB_MODULE_UNGUARDED,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("must stay gated behind cfg(test)/test-support", result.stderr)

    def test_rejects_production_test_support_dependency(self):
        target_build = API_MANIFEST + """
[target.'cfg(unix)'.build-dependencies]
fixture-runtime = { package = "kanto-runtime", path = "../runtime", features = ["test-support"] }
"""
        workspace_build = target_build.replace(
            'package = "kanto-runtime", path = "../runtime", ', "workspace = true, "
        )
        workspace = {
            "Cargo.toml": '[workspace.dependencies]\n'
            'fixture-runtime = { package = "kanto-runtime", path = "backend/runtime" }\n',
        }
        for manifest, files in (
            (MANIFEST_WITH_PROD_TEST_SUPPORT, {}),
            (target_build, {}),
            (workspace_build, workspace),
        ):
            with self.subTest(manifest=manifest):
                result = self.run_guard(files, api_manifest=manifest)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("kanto-runtime/test-support", result.stderr)

    def test_rejects_ingress_store_construction(self):
        result = self.run_guard(
            {
                "backend/api/src/lib.rs": (
                    "async fn broken() {\n"
                    "    let store = DurableStore::connect(\"sqlite:///tmp/x\").await;\n"
                    "}\n"
                )
            }
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("DurableStore::connect", result.stderr)

    def test_rejects_sqlx_as_a_server_dependency(self):
        result = self.run_guard({"backend/api/src/lib.rs": "pub fn ok() {}\n"}, MANIFEST_WITH_PROD_SQLX)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("must live under [dev-dependencies]", result.stderr)


if __name__ == "__main__":
    unittest.main()
