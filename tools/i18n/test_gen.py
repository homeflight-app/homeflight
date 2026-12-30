import importlib.util
import json
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

GEN = Path(__file__).resolve().with_name("gen.py")
ROOT = GEN.parents[2]
I18N = ROOT / "i18n"
PLACEHOLDER = re.compile(r"\{[^{}]+\}")

SPEC = importlib.util.spec_from_file_location("hf_gen", GEN)
gen = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gen)


def run_cli(*args) -> subprocess.CompletedProcess:
    return subprocess.run(
        [sys.executable, "-I", str(GEN), *map(str, args)],
        capture_output=True,
        text=True,
    )


def write_catalogues(root: Path, languages: dict) -> None:
    for lang, data in languages.items():
        (root / f"{lang}.json").write_text(json.dumps(data, ensure_ascii=False), encoding="utf-8")


class GenTest(unittest.TestCase):
    def test_android_placeholders_are_numbered_like_english(self):
        en = {
            "state.sending": "Sending to {name} — {percent} %",
            "plan.deadline": "If {name} does not receive it before {date}",
        }
        es = {
            "state.sending": "Enviando {percent} % a {name}",
            "plan.deadline": "Antes de {date} para {name}",
        }
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "i18n").mkdir()
            write_catalogues(root / "i18n", {"en": en, "es": es})
            out = root / "res"
            gen.generate("android", root / "i18n", out)
            en_xml = (out / "values" / "strings.xml").read_text(encoding="utf-8")
            es_xml = (out / "values-es" / "strings.xml").read_text(encoding="utf-8")
        self.assertIn(">Sending to %1$s — %2$s %%</string>", en_xml)
        self.assertIn(">Enviando %2$s %% a %1$s</string>", es_xml)
        self.assertIn(">If %1$s does not receive it before %2$s</string>", en_xml)
        self.assertIn(">Antes de %2$s para %1$s</string>", es_xml)

    def test_one_may_use_the_placeholders_of_other(self):
        en = {"a.one": "1 file", "a.other": "{count} files"}
        fr = {"a.one": "{count} fichier", "a.other": "{count} fichiers"}
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "i18n").mkdir()
            write_catalogues(root / "i18n", {"en": en, "fr": fr})
            gen.generate("android", root / "i18n", root / "res")
            xml = (root / "res" / "values-fr" / "strings.xml").read_text(encoding="utf-8")
            write_catalogues(root / "i18n", {"fr": {**fr, "a.one": "{name}"}})
            with self.assertRaises(gen.GenError):
                gen.generate("android", root / "i18n", root / "res2")
        self.assertIn('<item quantity="one">%1$s fichier</item>', xml)

    def test_apostrophes_are_escaped(self):
        with tempfile.TemporaryDirectory() as tmp:
            done = run_cli("android", tmp)
            self.assertEqual(done.returncode, 0, done.stderr)
            en_xml = (Path(tmp) / "values" / "strings.xml").read_text(encoding="utf-8")
            es_xml = (Path(tmp) / "values-es" / "strings.xml").read_text(encoding="utf-8")
        self.assertIn("@generated", en_xml)
        self.assertIn("You have reached today\\'s limit", en_xml)
        self.assertIn("%1$s\\'s computer will keep it", en_xml)
        self.assertNotIn("Today's limit", en_xml)
        self.assertIn("¿Cómo se llama este ordenador?", es_xml)

    def test_android_escaping_of_quotes_markup_and_percent(self):
        en = {
            "a.text": "@user & <tag> \"q\" \\ 's' {x} 100 %",
            "a.question": "?what",
            "plan.now": "Now",
        }
        es = {
            "a.text": "@user & <tag> \"q\" \\ 's' {x} 100 %",
            "a.question": "?qué",
            "plan.now": "Ahora",
        }
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write_catalogues(root, {"en": en, "es": es})
            out = root / "res"
            gen.generate("android", root, out)
            xml = (out / "values" / "strings.xml").read_text(encoding="utf-8")
            es_xml = (out / "values-es" / "strings.xml").read_text(encoding="utf-8")
        self.assertIn(
            r">\@user &amp; &lt;tag&gt; \"q\" \\ \'s\' %1$s 100 %%</string>",
            xml,
        )
        self.assertIn(r'<string name="a_question">\?what</string>', xml)
        self.assertIn(r'<string name="a_question">\?qué</string>', es_xml)

    def test_plural_pairs_become_plurals(self):
        with tempfile.TemporaryDirectory() as tmp:
            done = run_cli("android", tmp)
            self.assertEqual(done.returncode, 0, done.stderr)
            xml = (Path(tmp) / "values" / "strings.xml").read_text(encoding="utf-8")
        self.assertIn('<plurals name="thing_photos">', xml)
        self.assertIn('<item quantity="one">1 photo</item>', xml)
        self.assertIn('<item quantity="other">%1$s photos</item>', xml)
        self.assertNotIn('name="thing_photos_one"', xml)
        self.assertNotIn('name="thing_photos_other"', xml)

    def test_ios_catalogue_has_every_language(self):
        languages = sorted(path.stem for path in I18N.glob("*.json"))
        with tempfile.TemporaryDirectory() as tmp:
            done = run_cli("ios", tmp)
            self.assertEqual(done.returncode, 0, done.stderr)
            out = Path(tmp)
            catalogue = json.loads((out / "Localizable.xcstrings").read_text(encoding="utf-8"))
            self.assertTrue((out / "i18n-params.json").is_file())
        self.assertEqual(catalogue["sourceLanguage"], "en")
        self.assertGreaterEqual(len(languages), 2)
        for key in ("plan.now", "state.sending", "thing.photos"):
            self.assertIn(key, catalogue["strings"])
            localizations = catalogue["strings"][key]["localizations"]
            self.assertEqual(sorted(localizations), languages, key)
        self.assertNotIn("thing.photos.one", catalogue["strings"])
        sending = catalogue["strings"]["state.sending"]["localizations"]
        self.assertEqual(sending["en"]["stringUnit"]["value"], "Sending to %1$@ — %2$@ %%")
        self.assertEqual(sending["es"]["stringUnit"]["value"], "Enviando a %1$@ — %2$@ %%")
        plural = catalogue["strings"]["thing.photos"]["localizations"]["es"]["variations"]["plural"]
        self.assertEqual(plural["one"]["stringUnit"]["value"], "1 foto")
        self.assertEqual(plural["other"]["stringUnit"]["value"], "%1$lld fotos")
        title = catalogue["strings"]["received.title"]["localizations"]["en"]["variations"]["plural"]
        self.assertEqual(title["one"]["stringUnit"]["value"], "1 file from %2$@")
        self.assertEqual(title["other"]["stringUnit"]["value"], "%1$lld files from %2$@")

    def test_both_forms_of_a_pair_share_one_order(self):
        en = {
            "received.title.one": "1 file from {name}",
            "received.title.other": "{count} files from {name}",
            "extra.one": "only one {note}",
            "extra.other": "many {count}",
        }
        es = {
            "received.title.one": "1 archivo de {name}",
            "received.title.other": "{count} archivos de {name}",
            "extra.one": "solo uno {note}",
            "extra.other": "muchos {count}",
        }
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write_catalogues(root, {"en": en, "es": es})
            android_out = root / "res"
            ios_out = root / "ios"
            gen.generate("android", root, android_out)
            gen.generate("ios", root, ios_out)
            android_xml = (android_out / "values" / "strings.xml").read_text(encoding="utf-8")
            ios_catalogue = json.loads(
                (ios_out / "Localizable.xcstrings").read_text(encoding="utf-8")
            )
            params = json.loads((android_out / "i18n-params.json").read_text(encoding="utf-8"))
        self.assertIn('<item quantity="one">1 file from %2$s</item>', android_xml)
        self.assertIn('<item quantity="other">%1$s files from %2$s</item>', android_xml)
        self.assertIn('<item quantity="one">only one %2$s</item>', android_xml)
        self.assertIn('<item quantity="other">many %1$s</item>', android_xml)
        strings = ios_catalogue["strings"]
        title = strings["received.title"]["localizations"]["en"]["variations"]["plural"]
        self.assertEqual(title["one"]["stringUnit"]["value"], "1 file from %2$@")
        self.assertEqual(title["other"]["stringUnit"]["value"], "%1$lld files from %2$@")
        extra = strings["extra"]["localizations"]["en"]["variations"]["plural"]
        self.assertEqual(extra["one"]["stringUnit"]["value"], "only one %2$@")
        self.assertEqual(extra["other"]["stringUnit"]["value"], "many %1$lld")
        self.assertEqual(params, {"extra": ["count", "note"], "received.title": ["count", "name"]})

    def test_params_file_lists_every_key_with_placeholders(self):
        en = json.loads((I18N / "en.json").read_text(encoding="utf-8"))
        expected = {
            key
            for key, text in en.items()
            if PLACEHOLDER.search(text) and not key.endswith(".one")
            and not (key.endswith(".other") and key[:-6] + ".one" in en)
        }
        for key in en:
            if key.endswith(".other") and key[:-6] + ".one" in en:
                if PLACEHOLDER.search(en[key]) or PLACEHOLDER.search(en[key[:-6] + ".one"]):
                    expected.add(key[:-6])
        for mode in ("android", "ios"):
            with tempfile.TemporaryDirectory() as tmp:
                done = run_cli(mode, tmp)
                self.assertEqual(done.returncode, 0, done.stderr)
                params = json.loads((Path(tmp) / "i18n-params.json").read_text(encoding="utf-8"))
                self.assertEqual(sorted(params), sorted(expected), mode)
                self.assertEqual(params["state.sending"], ["name", "percent"])
                self.assertEqual(params["plan.deadline"], ["name", "date"])
                self.assertEqual(params["thing.photos"], ["count"])
                self.assertEqual(params["received.title"], ["count", "name"])
                self.assertNotIn("thing.photos.other", params)
                self.assertNotIn("received.title.one", params)
                self.assertNotIn("received.title.other", params)
                self.assertNotIn("plan.now", params)

    def test_params_command_prints_the_order(self):
        done = run_cli("params", "state.sending")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(done.stdout.strip(), "name percent")
        plural = run_cli("params", "received.title")
        self.assertEqual(plural.returncode, 0, plural.stderr)
        self.assertEqual(plural.stdout.strip(), "count name")
        component = run_cli("params", "received.title.one")
        self.assertEqual(component.returncode, 1)
        missing = run_cli("params", "no.such.key")
        self.assertEqual(missing.returncode, 1)
        self.assertIn("no.such.key", missing.stderr)

    def test_missing_key_fails_naming_language_and_key(self):
        en = {"app.name": "Homeflight", "common.ok": "OK", "common.back": "Back"}
        es = {"app.name": "Homeflight", "common.ok": "Aceptar"}
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write_catalogues(root, {"en": en, "es": es})
            out = root / "res"
            with self.assertRaises(gen.GenError) as caught:
                gen.generate("android", root, out)
            self.assertFalse((out / "values" / "strings.xml").exists())
            self.assertFalse((out / "values-es" / "strings.xml").exists())
            self.assertFalse((out / "i18n-params.json").exists())
        message = str(caught.exception)
        self.assertIn("es.json", message)
        self.assertIn("common.back", message)


if __name__ == "__main__":
    unittest.main()
