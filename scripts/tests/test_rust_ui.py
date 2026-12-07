"""Checks the structural gate, not application behavior."""
import importlib.util
from pathlib import Path
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "check-rust-ui.py"
spec = importlib.util.spec_from_file_location("rust_ui", SCRIPT)
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)


class RustUiTest(unittest.TestCase):
    def check_source(self, suffix, content):
        with tempfile.TemporaryDirectory(prefix="kanto-rust-ui-") as directory:
            path = Path(directory) / ("source" + suffix)
            path.write_text(content)
            return gate.violations(path)

    def test_rust_handlers_and_css_are_allowed(self):
        self.assertEqual(self.check_source(".rs", 'rsx! { button { onclick: move |_| save(), "Save" } }'), [])
        self.assertEqual(self.check_source(".css", 'button { color: red; }'), [])

    def test_script_assets_are_rejected_even_when_empty(self):
        for suffix in gate.SCRIPT_SUFFIXES:
            with self.subTest(suffix=suffix):
                self.assertTrue(self.check_source(suffix, ""))

    def test_rust_script_entry_points_are_rejected(self):
        for source in ('document::eval("x")', 'eval("x")', 'document::Script { src: asset }',
                       'script { "x" }', 'use dioxus::document::eval as run_script;'):
            with self.subTest(source=source):
                self.assertEqual(self.check_source(".rs", "\n" + source)[0][0], 2)

    def test_html_and_svg_script_entry_points_are_rejected(self):
        for suffix in (".html", ".svg"):
            for source in ('<script>x</script>', '<svg onload="x">', '<a href="JavaScript:x">'):
                with self.subTest(suffix=suffix, source=source):
                    self.assertTrue(self.check_source(suffix, source))

    def test_static_svg_is_allowed(self):
        self.assertEqual(self.check_source(".svg", '<svg><path d="M0 0L1 1"/></svg>'), [])


if __name__ == "__main__":
    unittest.main()
