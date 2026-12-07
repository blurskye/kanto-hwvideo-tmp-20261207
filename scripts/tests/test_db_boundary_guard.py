"""Checks the R1 production/test-skip predicate, not application behavior."""
import importlib.util
from pathlib import Path
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "check-db-boundary.py"
spec = importlib.util.spec_from_file_location("db_boundary", SCRIPT)
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)


class TestOnlyCfgTest(unittest.TestCase):
    def test_provably_test_only_cfg_is_accepted(self):
        for line in (
            "#[cfg(test)]",
            "    #[cfg(all(test, unix))]",
            '#[cfg(all(test, feature = "server"))]',
            "#![cfg(test)]",
        ):
            self.assertTrue(gate.is_test_only_cfg(line), line)

    def test_production_reachable_cfg_stays_scanned(self):
        for line in (
            "#[cfg(not(test))]",
            "#[cfg(any(test, unix))]",
            '#[cfg(feature = "test")]',
            '#[cfg(all(unix, feature = "test-support"))]',
            "#[cfg(all(unix, test))]",
            "#[cfg_attr(test, allow(dead_code))]",
        ):
            self.assertFalse(gate.is_test_only_cfg(line), line)

    def test_test_only_attributes_do_not_hide_a_one_line_owner(self):
        # The scanner only requires the attribute to be the whole line. An
        # attribute sharing a line with production code is conservatively
        # scanned, never skipped.
        self.assertFalse(gate.is_test_only_cfg("#[cfg(test)] use sqlx::SqlitePool;"))


class ProductionLinesTest(unittest.TestCase):
    """The whole-file exemption must require an inner cfg, not one test item."""

    def scan(self, source: str) -> str:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "fixture.rs"
            path.write_text(source)
            return "\n".join(text for _, text in gate.production_lines(path))

    def test_outer_test_item_does_not_hide_later_production_sql(self):
        scanned = self.scan(
            "#[cfg(test)]\n"
            "use sqlx::SqlitePool;\n"
            "\n"
            "#[cfg(not(test))]\n"
            "fn production() { let _ = sqlx::query(\"select 1\"); }\n"
        )
        self.assertIn("sqlx::query", scanned)
        self.assertIn("fn production", scanned)

    def test_inner_test_cfg_exempts_the_whole_file(self):
        scanned = self.scan(
            "#![cfg(test)]\n"
            "use sqlx::SqlitePool;\n"
            "fn fixture() { let _ = sqlx::query(\"select 1\"); }\n"
        )
        self.assertEqual(scanned, "")

    def test_nested_module_inner_test_cfg_does_not_exempt_the_file(self):
        scanned = self.scan(
            "mod fixtures {\n"
            "    #![cfg(test)]\n"
            "    use sqlx::SqlitePool;\n"
            "}\n"
            "fn production() { let _ = sqlx::query(\"select 1\"); }\n"
        )
        self.assertIn("fn production", scanned)
        self.assertIn("sqlx::query", scanned)

    def test_comment_braces_do_not_hide_a_nested_inner_test_cfg(self):
        scanned = self.scan(
            "mod fixtures {\n"
            "    // }\n"
            "    /* { */\n"
            "    #![cfg(test)]\n"
            "    use sqlx::SqlitePool;\n"
            "}\n"
            "fn production() { let _ = sqlx::query(\"select 1\"); }\n"
        )
        self.assertIn("fn production", scanned)
        self.assertIn("sqlx::query", scanned)

    def test_inner_cfg_inside_raw_string_does_not_exempt_the_file(self):
        # Raw string contents are data, not attributes; the `const` item line
        # ends the leading header, so the production line stays scanned.
        for source in (
            'const SAMPLE: &str = r#"\\n#![cfg(test)]\\n"#;\n'
            'fn production() { let _ = sqlx::query("select 1"); }\n',
            'const SAMPLE: &str = r#"\n'
            '#![cfg(test)]\n'
            '"#;\n'
            'fn production() { let _ = sqlx::query("select 1"); }\n',
        ):
            with self.subTest(source=source):
                scanned = self.scan(source)
                self.assertIn("fn production", scanned)
                self.assertIn("sqlx::query", scanned)

    def test_inner_cfg_inside_nested_block_comment_does_not_exempt_the_file(self):
        scanned = self.scan(
            "/*\n"
            " /*nested*/\n"
            " #![cfg(test)]\n"
            "*/\n"
            'fn production(){sqlx::query("select 1");}\n'
        )
        self.assertIn("fn production", scanned)
        self.assertIn("sqlx::query", scanned)

    def test_unterminated_block_comment_before_inner_cfg_keeps_file_scanned(self):
        scanned = self.scan(
            "/* license text\n"
            "#![cfg(test)]\n"
            'fn production() { let _ = sqlx::query("select 1"); }\n'
        )
        self.assertIn("sqlx::query", scanned)

    def test_multiline_inner_attribute_keeps_the_file_scanned(self):
        scanned = self.scan(
            "#![cfg(\n"
            "    test\n"
            ")]\n"
            'fn production() { let _ = sqlx::query("select 1"); }\n'
        )
        self.assertIn("sqlx::query", scanned)

    def test_outer_cfg_before_inner_cfg_does_not_exempt_the_file(self):
        scanned = self.scan(
            "#[cfg(not(test))]\n"
            "#![cfg(test)]\n"
            'fn production() { let _ = sqlx::query("select 1"); }\n'
        )
        self.assertIn("sqlx::query", scanned)

    def test_comment_only_header_before_inner_test_cfg_still_exempts(self):
        for source in (
            "//! crate docs\n#![cfg(test)]\n"
            'fn fixture() { let _ = sqlx::query("select 1"); }\n',
            "/* license */\n#![cfg(test)]\n"
            'fn fixture() { let _ = sqlx::query("select 1"); }\n',
            "#![allow(dead_code)]\n#![cfg(test)]\n"
            'fn fixture() { let _ = sqlx::query("select 1"); }\n',
        ):
            with self.subTest(source=source):
                self.assertEqual(self.scan(source), "")

    def test_inner_production_reachable_cfg_does_not_exempt_the_file(self):
        for attribute in (
            "#![cfg(not(test))]",
            "#![cfg(any(test, unix))]",
            '#![cfg(feature = "test")]',
        ):
            with self.subTest(attribute=attribute):
                scanned = self.scan(
                    attribute + "\nfn production() { let _ = sqlx::query(\"select 1\"); }\n"
                )
                self.assertIn("sqlx::query", scanned)

    def test_production_reachable_item_attributes_keep_their_bodies_scanned(self):
        for attribute in (
            "#[cfg(not(test))]",
            "#[cfg(any(test, unix))]",
            '#[cfg(feature = "test")]',
        ):
            with self.subTest(attribute=attribute):
                scanned = self.scan(
                    attribute + "\nfn production() { let _ = sqlx::query(\"select 1\"); }\n"
                )
                self.assertIn("sqlx::query", scanned)

    def test_test_only_items_are_skipped_without_hiding_following_owner(self):
        fixtures = (
            "mod fixtures {\n"
            "    // These braces do not extend the module: {{{\n"
            "    /* nested /* { */ comment */\n"
            '    const TEXT: &str = r#"{\n'
            '    }{"#;\n'
            '    fn f() { let _ = sqlx::query("select 1 /* { */"); }\n'
            "}\n"
            "#[cfg(all(test, unix))]\n"
            "fn helper() { let _ = sqlx::query(\"select 1\"); }\n",
            'macro_rules! helper { () => { sqlx::query("select 1 /* { */") } }\n',
            "macro_rules\n    ! /* header comment */\n"
            '    helper { () => { sqlx::query("select 1") } }\n',
            'macro_rules! helper ( () => { sqlx::query("select 1") } );\n',
            'macro_rules! helper [ () => { sqlx::query("select 1") } ]\n;\n',
        )
        for fixture in fixtures:
            with self.subTest(fixture=fixture):
                scanned = self.scan(
                    "#[cfg(test)]\n" + fixture
                    + 'fn production() { let _ = sqlx::query("select 2"); }\n'
                )
                self.assertEqual(scanned, 'fn production() { let _ = sqlx::query("select 2"); }')


if __name__ == "__main__":
    unittest.main()
