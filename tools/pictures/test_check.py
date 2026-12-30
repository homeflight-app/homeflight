import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

CHECK = Path(__file__).resolve().with_name("check.py")
SHIPPED = CHECK.parents[2] / "i18n/pictures/pictures.json"


def run(change=lambda pictures: None) -> tuple[int, str]:
    data = json.loads(SHIPPED.read_text(encoding="utf-8"))
    change(data["pictures"])
    with tempfile.TemporaryDirectory() as tmp:
        copy = Path(tmp) / "pictures.json"
        copy.write_text(json.dumps(data, ensure_ascii=False), encoding="utf-8")
        done = subprocess.run([sys.executable, "-I", str(CHECK), str(copy)], capture_output=True, text=True)
        return done.returncode, done.stdout


class CheckTest(unittest.TestCase):
    def assert_fails(self, change, message: str):
        code, out = run(change)
        self.assertEqual(code, 1, out)
        self.assertIn(message, out)

    def test_the_shipped_file_passes(self):
        self.assertEqual(run(), (0, ""))

    def test_a_missing_picture_fails(self):
        self.assert_fails(lambda p: p.pop(), "index 0 to 63")

    def test_a_swapped_order_fails(self):
        def swap(p):
            p[0], p[1] = p[1], p[0]

        self.assert_fails(swap, "in order")

    def test_a_relative_command_fails(self):
        self.assert_fails(lambda p: p[0].update(d=p[0]["d"] + " l 1 1"), "picture 0: d has")

    def test_a_name_that_differs_from_the_catalogue_fails(self):
        self.assert_fails(lambda p: p[5].update(es="lobo"), "picture 5: es name 'lobo'")


if __name__ == "__main__":
    unittest.main()
