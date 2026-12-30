import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

CHECK = Path(__file__).resolve().with_name("check.py")

EN = {
    "app.name": "Homeflight",
    "common.ok": "OK",
    "common.cancel": "Cancel",
    "common.remove": "Remove",
    "common.back": "Back",
}
ES = {
    "app.name": "Homeflight",
    "common.ok": "Aceptar",
    "common.cancel": "Cancelar",
    "common.remove": "Eliminar",
    "common.back": "Atrás",
}


def run(en: dict, es: dict) -> tuple[int, str]:
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root / "en.json").write_text(json.dumps(en, ensure_ascii=False), encoding="utf-8")
        (root / "es.json").write_text(json.dumps(es, ensure_ascii=False), encoding="utf-8")
        done = subprocess.run([sys.executable, "-I", str(CHECK), str(root)], capture_output=True, text=True)
        return done.returncode, done.stdout


class CheckTest(unittest.TestCase):
    def test_good_files_pass(self):
        one, other = "plan.photos.one", "plan.photos.other"
        en = {**EN, one: "{count} photo", other: "{count} photos"}
        es = {**ES, one: "{count} foto", other: "{count} fotos"}
        code, out = run(en, es)
        self.assertEqual(code, 0, out)
        self.assertEqual(out, "")

    def test_missing_key_fails(self):
        es = {key: value for key, value in ES.items() if key != "common.back"}
        code, out = run(EN, es)
        self.assertEqual(code, 1)
        self.assertIn("missing key common.back", out)

    def test_different_placeholders_fail(self):
        en = {**EN, "plan.now": "{name} now"}
        es = {**ES, "plan.now": "Ahora {time}"}
        code, out = run(en, es)
        self.assertEqual(code, 1)
        self.assertIn("plan.now", out)

    def test_forbidden_word_fails(self):
        es = {**ES, "common.cancel": "Cancelar contacto"}
        code, out = run(EN, es)
        self.assertEqual(code, 1)
        self.assertIn("forbidden word", out)

    def test_one_may_use_the_placeholders_of_other(self):
        one, other = "plan.photos.one", "plan.photos.other"
        en = {**EN, one: "1 photo for {name}", other: "{count} photos for {name}"}
        es = {**ES, one: "{count} foto para {name}", other: "{count} fotos para {name}"}
        code, out = run(en, es)
        self.assertEqual(code, 0, out)
        for wrong in ("{count} foto", "1 foto para {name} {size}"):
            code, out = run(en, {**es, one: wrong})
            self.assertEqual(code, 1, wrong)

    def test_door_key_picture_is_allowed(self):
        en, es = {**EN, "picture.63": "key"}, {**ES, "picture.63": "clave"}
        code, out = run(en, es)
        self.assertEqual(code, 0, out)

    def test_missing_lists_both_texts(self):
        with tempfile.TemporaryDirectory() as tmp:
            for code, texts in (("en", EN), ("es", ES)):
                (Path(tmp) / f"{code}.json").write_text(json.dumps(texts), encoding="utf-8")
            done = subprocess.run(
                [sys.executable, "-I", str(CHECK), "--missing", "gl", tmp], capture_output=True, text=True
            )
        self.assertEqual(done.returncode, 0)
        self.assertIn("common.back\n  en: Back\n  es: ", done.stdout)

    def test_one_without_other_fails(self):
        en = {**EN, "plan.photos.one": "{count} photo"}
        code, out = run(en, ES)
        self.assertEqual(code, 1)
        self.assertIn("has no .other key", out)

    def test_empty_text_fails(self):
        es = {**ES, "common.back": " "}
        code, out = run(EN, es)
        self.assertEqual(code, 1)
        self.assertIn("empty text", out)


if __name__ == "__main__":
    unittest.main()
