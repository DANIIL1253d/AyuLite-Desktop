import importlib.util
from pathlib import Path
import struct
import unittest

spec = importlib.util.spec_from_file_location('release', Path(__file__).with_name('package-release.py'))
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)


class ReleaseChecks(unittest.TestCase):
    def test_only_project_sources_can_enter_the_archive(self):
        for name in ['src/app.rs', 'assets/icon.png', 'vendor/grammers-client/src/lib.rs',
                     '.github/workflows/windows-release.yml', 'scripts/package-release.py',
                     'scripts/licenses/egui-MIT.txt', 'scripts/licenses/dasp-MIT.txt', 'scripts/licenses/symphonia-MPL-2.0.txt', 'docs/changes-0.1.4.md', 'docs/changes-0.1.5.md', 'docs/changes-0.1.6.md', 'assets/emoji.zip', 'assets/emoji-LICENSE-GRAPHICS']:
            self.assertTrue(release.source_allowed(name), name)
        for name in ['profile/session.dat', 'src/profile/session.rs', 'src/appearance.dat',
                     'target/release/client.exe', 'tdata/key_data', 'src/cache.sqlite3',
                     'scripts/dependency-tree.txt', '.env', '../README.md', '/README.md',
                     'C:/README.md', 'src\\app.rs', 'assets/themes/private.tdesktop-theme']:
            self.assertFalse(release.source_allowed(name), name)

    def test_exe_rejects_truncation_wrong_architecture_and_preview_fixtures(self):
        data = bytearray(2 * 1024 * 1024 + 512)
        data[:2] = b'MZ'
        struct.pack_into('<I', data, 0x3c, 128)
        data[128:132] = b'PE\0\0'
        struct.pack_into('<HH', data, 132, 0x8664, 1)
        struct.pack_into('<H', data, 148, 240)
        struct.pack_into('<H', data, 152, 0x20b)
        struct.pack_into('<II', data, 152 + 240 + 16, 512, 512)
        release.validate_exe(data)
        for broken in [data[:200], b'not an executable', data + b'AYULITE_PREVIEW_SCREEN',
                       data + b'PUBLIC-UI-FIXTURE-NOT-A-LOGIN-TOKEN']:
            with self.assertRaises(ValueError):
                release.validate_exe(broken)
        struct.pack_into('<H', data, 132, 0x14c)
        with self.assertRaises(ValueError):
            release.validate_exe(data)


if __name__ == '__main__':
    unittest.main()
