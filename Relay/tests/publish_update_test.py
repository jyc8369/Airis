"""게시 스크립트 시험. 임시 폴더만 쓴다. 실행: python3 -m unittest tests/publish_update_test.py (Relay 폴더에서)"""
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "..", "tools", "publish_update.py")


class PublishUpdateTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="publish-update-")
        self.dist = os.path.join(self.tmp, "dist")
        self.updates = os.path.join(self.dist, "updates")
        self.src = os.path.join(self.tmp, "src")
        os.makedirs(self.src)

    def source(self, name, data):
        path = os.path.join(self.src, name)
        with open(path, "wb") as f:
            f.write(data)
        return path

    def run_script(self, *args):
        return subprocess.run([sys.executable, SCRIPT, *args], capture_output=True, text=True)

    def manifest(self, folder=None):
        with open(os.path.join(folder or self.updates, "manifest.json"), encoding="utf-8") as f:
            return json.load(f)

    def test_android_publishes_file_manifest_and_apk_copy(self):
        data = b"apk-bytes" * 1000
        src = self.source("app.apk", data)
        r = self.run_script("android", src, "0.1.2", "--code", "6", "--dir", self.updates)
        self.assertEqual(r.returncode, 0, r.stderr)
        sha = hashlib.sha256(data).hexdigest()
        self.assertEqual(
            self.manifest(),
            {"android": {"version": "0.1.2", "code": 6, "size": len(data), "sha256": sha}},
        )
        with open(os.path.join(self.updates, "android.apk"), "rb") as f:
            self.assertEqual(f.read(), data)
        with open(os.path.join(self.dist, "airis.apk"), "rb") as f:
            self.assertEqual(f.read(), data)
        self.assertEqual(sorted(os.listdir(self.updates)), ["android.apk", "manifest.json"])

    def test_other_platforms_keep_each_other_and_android_needs_code(self):
        self.assertEqual(self.run_script("android", self.source("a", b"x"), "0.1.2", "--dir", self.updates).returncode, 1)
        self.assertEqual(self.run_script("android", self.source("a", b"x"), "0.1.2", "--code", "0", "--dir", self.updates).returncode, 1)
        self.assertEqual(self.run_script("android", self.source("a", b"x"), "0.1.2", "--code", "6", "--dir", self.updates).returncode, 0)
        r = self.run_script("windows", self.source("w.exe", b"MZ"), "0.1.2", "--dir", self.updates)
        self.assertEqual(r.returncode, 0, r.stderr)
        r = self.run_script("macos", self.source("m.dmg", b"dmg"), "0.1.2", "--dir", self.updates)
        self.assertEqual(r.returncode, 0, r.stderr)
        m = self.manifest()
        self.assertEqual(sorted(m), ["android", "macos", "windows"])
        self.assertNotIn("code", m["windows"])
        self.assertNotIn("code", m["macos"])
        self.assertEqual(m["windows"]["size"], 2)
        self.assertFalse(os.path.exists(os.path.join(self.dist, "windows.exe")))

    def test_republish_replaces_version_and_leaves_no_temp_files(self):
        self.run_script("windows", self.source("w1", b"one"), "0.1.1", "--dir", self.updates)
        r = self.run_script("windows", self.source("w2", b"second!"), "0.1.2", "--dir", self.updates)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.manifest()["windows"]["version"], "0.1.2")
        self.assertEqual(self.manifest()["windows"]["size"], 7)
        with open(os.path.join(self.updates, "windows.exe"), "rb") as f:
            self.assertEqual(f.read(), b"second!")
        self.assertEqual(sorted(os.listdir(self.updates)), ["manifest.json", "windows.exe"])

    def test_rejects_bad_input(self):
        src = self.source("ok", b"data")
        cases = [
            ("linux", src, "0.1.2", []),
            ("windows", src, "0.1", []),
            ("windows", src, "0.1.2-beta", []),
            ("windows", src, "0.1.2", ["--code", "3"]),
            ("windows", os.path.join(self.src, "missing"), "0.1.2", []),
            ("windows", self.source("empty", b""), "0.1.2", []),
        ]
        for platform, file, version, extra in cases:
            r = self.run_script(platform, file, version, "--dir", self.updates, *extra)
            self.assertNotEqual(r.returncode, 0, (platform, version, extra))
        self.assertFalse(os.path.exists(os.path.join(self.updates, "manifest.json")))

    def test_rejects_symlink_source(self):
        real = self.source("real", b"data")
        link = os.path.join(self.src, "link")
        os.symlink(real, link)
        r = self.run_script("windows", link, "0.1.2", "--dir", self.updates)
        self.assertNotEqual(r.returncode, 0)
        self.assertFalse(os.path.exists(os.path.join(self.updates, "windows.exe")))

    def test_corrupt_manifest_is_not_overwritten(self):
        os.makedirs(self.updates)
        path = os.path.join(self.updates, "manifest.json")
        with open(path, "w", encoding="utf-8") as f:
            f.write("{broken")
        r = self.run_script("windows", self.source("w", b"x"), "0.1.2", "--dir", self.updates)
        self.assertNotEqual(r.returncode, 0)
        with open(path, encoding="utf-8") as f:
            self.assertEqual(f.read(), "{broken")
        self.assertFalse(os.path.exists(os.path.join(self.updates, "windows.exe")))

    def test_env_folder_and_explicit_apk_path(self):
        env = dict(os.environ, AIRIS_UPDATES_DIR=self.updates)
        apk = os.path.join(self.tmp, "elsewhere.apk")
        r = subprocess.run(
            [sys.executable, SCRIPT, "android", self.source("a", b"apkdata"), "0.1.2", "--code", "6", "--apk", apk],
            capture_output=True, text=True, env=env,
        )
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue(os.path.exists(os.path.join(self.updates, "android.apk")))
        with open(apk, "rb") as f:
            self.assertEqual(f.read(), b"apkdata")


if __name__ == "__main__":
    unittest.main()
