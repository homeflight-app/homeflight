"""The secrets of signing: when a release takes them, and that no command line shows Apple's password."""

import os
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SECRET = "abcd-efgh-secret"
REAL = shutil.which("expect") is not None
SIGNED = {
    "APPLE_SIGNING_IDENTITY": "Developer ID Application: Example",
    "APPLE_ID": "ana@example.com",
    "APPLE_TEAM_ID": "TEAM",
}
# Every tool of the Mac: it writes down how it was called, and whether it was given the password.
FAKE = """#!/bin/bash
name=$(basename "$0")
printf '%s\\n' "$name $* [password: ${APPLE_PASSWORD+yes}]" >>"$LOG"
case "$name $*" in
  npm*bundle*) # As tauri: the app, the image made of it, and the image signed.
    set -e
    out="$CARGO_TARGET_DIR/universal-apple-darwin/release/bundle"
    mkdir -p "$out/dmg" "$out/macos/Homeflight.app"
    hdiutil create -srcfolder "$out/macos/Homeflight.app" "$out/dmg/Homeflight.dmg"
    codesign -s "$APPLE_SIGNING_IDENTITY" "$out/dmg/Homeflight.dmg" ;;
  "hdiutil create"*) : >"${!#}" ;;
  "xcrun $REFUSED "*Homeflight.app) exit 65 ;;
  lipo*) echo "x86_64 arm64" ;;
  uuidgen*) echo 1-2-3 ;;
  "xcrun notarytool store-credentials"*)
    read -rsp "App-specific password for $APPLE_ID: " typed </dev/tty
    [ "$typed" = "$EXPECTED" ] || exit 1
    echo "typed at the prompt" >>"$LOG" ;;
esac
"""
# Where there is no `expect`: it only writes down that it was called.
FAKE_EXPECT = """#!/bin/bash
printf 'expect %s\\n' "$*" >>"$LOG"
"""


def bundle(**given) -> tuple[subprocess.CompletedProcess, list[str]]:
    """`scripts/mac-dmg bundle` among those tools, and what was called."""
    with tempfile.TemporaryDirectory() as tmp:
        bin_dir, log = Path(tmp, "bin"), Path(tmp, "log")
        bin_dir.mkdir()
        tools = ["npm", "hdiutil", "lipo", "codesign", "spctl", "xcrun", "security", "uuidgen", "ditto"]
        for name in tools + ([] if REAL else ["expect"]):
            tool = bin_dir / name
            tool.write_text(FAKE if name != "expect" else FAKE_EXPECT)
            tool.chmod(0o755)
        env = {k: v for k, v in os.environ.items() if not k.startswith("APPLE_")}
        env |= {"PATH": f"{bin_dir}:{env['PATH']}", "LOG": str(log), "CARGO_TARGET_DIR": tmp}
        env |= {"EXPECTED": SECRET, "REFUSED": "nothing"} | given
        done = subprocess.run(
            [ROOT / "scripts/mac-dmg", "bundle"], env=env, capture_output=True, text=True
        )
        return done, log.read_text().splitlines()


class Signing(unittest.TestCase):
    def test_the_password_is_on_no_command_line_and_tauri_does_not_get_it(self):
        done, calls = bundle(**SIGNED, APPLE_PASSWORD=SECRET)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertNotIn(SECRET, "\n".join(calls) + done.stdout + done.stderr)
        tauri = [call for call in calls if call.startswith("npm")]
        self.assertEqual([call.endswith("[password: ]") for call in tauri], [True])
        submit = [call for call in calls if "notarytool submit" in call]
        self.assertEqual(len(submit), 2)
        for call in submit:
            self.assertIn("--keychain-profile homeflight", call)
        self.assertTrue(any("delete-keychain" in call for call in calls))

    def test_the_app_has_its_ticket_before_the_image_is_made_and_the_image_its_own(self):
        done, calls = bundle(**SIGNED, APPLE_PASSWORD=SECRET)
        self.assertEqual(done.returncode, 0, done.stderr)
        steps = [
            r"ditto -c -k --keepParent \S+/macos/Homeflight\.app \S+/app\.zip ",
            r"xcrun notarytool submit \S+/app\.zip .*--wait",
            r"xcrun stapler staple \S+/macos/Homeflight\.app ",
            r"hdiutil create ",
            r"codesign -s \S.*\.dmg ",
            r"xcrun notarytool submit \S+\.dmg .*--wait",
            r"xcrun stapler staple \S+\.dmg ",
            r"xcrun stapler validate \S+\.dmg ",
            r"xcrun stapler validate \S+/Homeflight\.app ",
        ]
        at = [[i for i, call in enumerate(calls) if re.match(step, call)] for step in steps]
        self.assertEqual([len(found) for found in at], [1] * len(steps), calls)
        self.assertEqual(at, sorted(at), calls)

    def test_an_app_without_its_ticket_ends_it(self):
        for refused in ("stapler staple", "stapler validate"):
            done, calls = bundle(**SIGNED, APPLE_PASSWORD=SECRET, REFUSED=refused)
            self.assertNotEqual(done.returncode, 0, refused)
            made = [call for call in calls if call.startswith("hdiutil create")]
            self.assertEqual(len(made), int(refused == "stapler validate"))
            self.assertTrue(any("delete-keychain" in call for call in calls))

    @unittest.skipUnless(REAL, "no expect here")
    def test_the_password_is_typed_and_one_that_is_refused_ends_it(self):
        self.assertIn("typed at the prompt", bundle(**SIGNED, APPLE_PASSWORD=SECRET)[1])
        done, calls = bundle(**SIGNED, APPLE_PASSWORD="another")
        self.assertNotEqual(done.returncode, 0)
        self.assertFalse([call for call in calls if "notarytool submit" in call])
        self.assertTrue(any("delete-keychain" in call for call in calls))

    def test_without_an_identity_nothing_is_notarised(self):
        done, calls = bundle()
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertFalse([call for call in calls if re.match("xcrun|security|ditto", call)])
        self.assertEqual(len([call for call in calls if call.startswith("hdiutil create")]), 1)

    def test_only_a_tag_looks_for_the_signing_secrets(self):
        text = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        steps = re.findall(r"- id: signing\n(.*?)\n      - ", text, re.S)
        self.assertEqual(len(steps), 2)
        for step in steps:
            self.assertIn("if: github.event_name == 'push' && github.ref_type == 'tag'\n", step)
        # Every other step that is given one waits for what that step said.
        for step in re.split(r"\n      - ", text):
            if re.search(r"(APPLE|WINDOWS)_\w+: \$\{\{ secrets\.", step):
                self.assertIn("if: steps.signing.outputs.signed == 'true'\n", step)

    def test_the_windows_certificate_is_gone_before_anything_is_built(self):
        text = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        cleared = "Remove-Item $pfx, Env:WINDOWS_CERTIFICATE, Env:WINDOWS_CERTIFICATE_PASSWORD"
        after = text.split("Import-PfxCertificate", 1)[1]
        self.assertIn(cleared, after.split("npm.cmd", 1)[0])


if __name__ == "__main__":
    unittest.main()
