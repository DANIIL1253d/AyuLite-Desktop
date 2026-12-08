"""Build a portable release only from explicit project files and installed crate licenses."""
from pathlib import Path
import argparse
import hashlib
import json
import os
import re
import shutil
import struct
import subprocess
import tomllib
import zipfile

root = Path(__file__).resolve().parents[1]
version = tomllib.loads((root / 'Cargo.toml').read_text(encoding='utf-8'))['package']['version']
portable_docs = ['features.md', 'performance.md', 'changes-0.1.1.md', 'changes-0.1.2.md', 'changes-0.1.3.md', 'changes-0.1.4.md', 'changes-0.1.5.md', 'changes-0.1.6.md', 'changes-0.1.7.md']
upstream_licenses = ['accesskit-MIT.txt', 'clipboard-win-BSL.txt', 'egui-MIT.txt', 'gl-rs-APACHE.txt', 'profiling-MIT.txt', 'dasp-MIT.txt', 'symphonia-MPL-2.0.txt']
registry_roots = list((Path(os.environ.get('CARGO_HOME', Path.home() / '.cargo')) / 'registry/src').glob('*'))
registry = next((p for p in registry_roots if (p / 'egui-0.33.3').is_dir()), Path('/nonexistent'))


def validate_exe(data):
    try:
        if len(data) < 2 * 1024 * 1024 or data[:2] != b'MZ':
            raise ValueError('Missing Windows executable')
        pe = struct.unpack_from('<I', data, 0x3c)[0]
        if data[pe:pe+4] != b'PE\0\0' or struct.unpack_from('<H', data, pe+4)[0] != 0x8664 or struct.unpack_from('<H', data, pe+24)[0] != 0x20b:
            raise ValueError('Expected Windows x64 PE32+')
        count = struct.unpack_from('<H', data, pe+6)[0]
        optional = struct.unpack_from('<H', data, pe+20)[0]
        if not 1 <= count <= 96:
            raise ValueError('Invalid PE sections')
        for i in range(count):
            size, offset = struct.unpack_from('<II', data, pe+24+optional+i*40+16)
            if offset+size > len(data):
                raise ValueError('Truncated PE section')
        if any(s in data for s in [b'AYULITE_PREVIEW_SCREEN', b'AYULITE_PREVIEW_TO', b'PUBLIC-UI-FIXTURE-NOT-A-LOGIN-TOKEN']):
            raise ValueError('Do not distribute a diagnostic UI preview build')
    except struct.error as e:
        raise ValueError('Truncated PE header') from e


def source_allowed(name):
    if '\\' in name or ':' in name or name.startswith('/'):
        return False
    path = Path(name)
    parts = path.parts
    if path.is_absolute() or '..' in parts or not parts:
        return False
    if {part.lower() for part in parts} & {'profile', 'profiles', 'target', '.git', 'tdata', 'integration-profiles', 'test-profiles', 'secrets', 'credentials'}:
        return False
    if re.search(r'\.session($|\.)|\.sqlite(?:3)?($|[.-])|\.db($|[.-])|\.log$|settings\.dat', name, re.I):
        return False
    if name in {'.cargo/config.toml', '.gitattributes', '.gitignore', 'Cargo.toml', 'Cargo.lock', 'LICENSE', 'NOTICE.md', 'README.md', 'build.rs', 'scripts/measure-client.ps1', 'scripts/package-release.py', 'scripts/test-package-release.py', '.github/workflows/windows-release.yml'}:
        return True
    if name in {'scripts/licenses/' + n for n in upstream_licenses}:
        return True
    if parts[0] == 'src':
        return path.suffix == '.rs'
    if len(parts) == 2 and parts[0] == 'docs':
        return parts[1] in {'benchmark.json', 'design.md', 'plan.md', *portable_docs}
    if parts[0] == 'assets':
        return name in {'assets/icon.ico', 'assets/icon.png', 'assets/emoji.zip', 'assets/emoji-LICENSE-GRAPHICS', 'assets/themes/default.tdesktop-palette', 'assets/themes/night.tdesktop-theme'} or (len(parts) == 3 and parts[1] in {'chat', 'settings'} and path.suffix == '.png')
    if len(parts) >= 3 and parts[:2] in {('vendor', 'grammers-client'), ('vendor', 'grammers-mtsender')}:
        return ((len(parts) == 3 and parts[2] in {'.cargo-ok', '.cargo_vcs_info.json', 'Cargo.toml', 'Cargo.toml.orig', 'Cargo.lock', 'DEPS.md', 'LICENSE-APACHE', 'LICENSE-MIT', 'README.md'})
                or (len(parts) >= 4 and parts[2] in {'src', 'examples', 'tests'} and path.suffix == '.rs')
                or name == 'vendor/grammers-client/examples/README.md')
    return False


def licenses():
    packages = sorted(set(re.findall(r'^([\w-]+) v([^\s]+)', subprocess.check_output(['cargo', 'tree', '--locked', '--target', 'x86_64-pc-windows-msvc', '--prefix', 'none'], cwd=root).decode('utf-8'), re.M)))
    notes = [f'AyuLite Rust {version} - dependency notices', '',
             'Cargo Windows x64 dependency graph, including build dependencies.',
             'Original licenses apply. Font license texts are included separately.', '']
    missing = []
    for name, crate_version in packages:
        if name == 'ayulite-rust':
            continue
        source = root / 'vendor' / name if (root / 'vendor' / name / 'Cargo.toml').exists() else registry / f'{name}-{crate_version}'
        manifest = tomllib.loads((source / 'Cargo.toml').read_text(encoding='utf-8'))['package']
        assert manifest['name'] == name and manifest['version'] == crate_version
        license_name = manifest.get('license', 'see license file')
        notes.append(f'{name} {crate_version}: {license_name}')
        if manifest.get('repository'):
            notes.append(manifest['repository'])
        candidates = [p for p in source.rglob('*') if p.is_file() and
                      (re.search(r'license|licence|copyright|copying|notice|^ofl\.|^ufl\.', p.name, re.I) or
                       ('fonts' in p.parts and p.suffix == '.txt')) and p.stat().st_size < 2_000_000]
        if not candidates:
            if name == 'qrcodegen':
                # The published crate keeps its original MIT notice in the source header.
                original = (source / 'src/lib.rs').read_text(encoding='utf-8')
                header, end, _ = original.partition('*/')
                assert original.startswith('/*') and end and 'Copyright (c) Project Nayuki. (MIT License)' in header
                assert 'Permission is hereby granted' in header and 'Software.' in header
                upstream = stage / 'licenses/upstream/qrcodegen-MIT.txt'
                upstream.parent.mkdir(parents=True, exist_ok=True)
                upstream.write_text(header + end + '\n', encoding='utf-8')
                candidates = [upstream]
            elif name.startswith('grammers-'):
                candidates = list((root/'vendor/grammers-client').glob('LICENSE-*'))
            else:
                group = ('egui-MIT.txt' if name in {'ecolor','eframe','egui','egui-winit','egui_glow','emath','epaint'} else
                         'accesskit-MIT.txt' if name.startswith('accesskit') else
                         'clipboard-win-BSL.txt' if name == 'clipboard-win' else
                         'gl-rs-APACHE.txt' if name in {'gl_generator','khronos_api'} else
                         'dasp-MIT.txt' if name == 'dasp_sample' else
                         'symphonia-MPL-2.0.txt' if name in {'symphonia','symphonia-core','symphonia-format-ogg','symphonia-metadata','symphonia-utils-xiph'} else
                         'profiling-MIT.txt' if name == 'profiling' else None)
                if group:
                    candidates = [root/'scripts/licenses'/group]
            if not candidates:
                missing.append(name)
        for path in candidates:
            relative = path.relative_to(source) if path.is_relative_to(source) else Path('UPSTREAM-'+path.name)
            target = stage / 'licenses' / f'{name}-{crate_version}' / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(path, target)
        notes.append('')
    emoji_license=stage/'licenses/twemoji/LICENSE-GRAPHICS'
    emoji_license.parent.mkdir(parents=True,exist_ok=True)
    shutil.copyfile(root/'assets/emoji-LICENSE-GRAPHICS',emoji_license)
    notes += ['Twemoji graphics: Twitter, Inc. and other contributors. CC BY 4.0.',
              'https://github.com/jdecked/twemoji/tree/b6b55fef1e8636b540a6d016a4729ca8cdf2e60b',
              '64 original PNG files are unchanged; distributed together in assets/emoji.zip.', '']
    (stage / 'THIRD_PARTY_NOTICES.txt').write_text('\n'.join(notes), encoding='utf-8')
    assert not missing, f'Unresolved license files: {missing}'
    return len(packages)-1

def digest(data):
    return hashlib.sha256(data).hexdigest()


def package(exe, destination):
    global stage
    stage = destination.resolve()
    stage.mkdir(parents=True, exist_ok=True)
    if any(stage.iterdir()):
        raise ValueError('Use a new empty output directory')
    if subprocess.check_output(['git', 'status', '--porcelain', '--untracked-files=normal', '--', '.'], cwd=root).strip():
        raise ValueError('Commit the complete source before packaging')
    names = [s.decode('utf-8') for s in subprocess.check_output(['git', 'ls-files', '-z', '--', '.'], cwd=root).split(b'\0') if s]
    for name in names:
        path = root / name
        if not source_allowed(name) or not path.resolve().is_relative_to(root) or not path.is_file() or path.is_symlink():
            raise ValueError(f'Unexpected source path: {name}')
    data = exe.read_bytes()
    validate_exe(data)
    payload = stage / 'portable'
    payload.mkdir()
    shutil.copyfile(exe, payload / 'AyuLiteRust.exe')
    # License collection writes only to the new output tree.
    stage = payload
    count = licenses()
    for name in ['README.md', 'LICENSE', 'NOTICE.md']:
        shutil.copyfile(root / name, payload / name)
    (payload / 'docs').mkdir()
    for name in portable_docs:
        shutil.copyfile(root / 'docs' / name, payload / 'docs' / name)
    portable = destination / f'AyuLite-{version}-Windows-x64.zip'
    entries = [payload/n for n in ['AyuLiteRust.exe', 'README.md', 'LICENSE', 'NOTICE.md', 'THIRD_PARTY_NOTICES.txt']]
    entries += [payload/'docs'/n for n in portable_docs]
    entries += sorted(p for p in (payload/'licenses').rglob('*') if p.is_file())
    with zipfile.ZipFile(portable, 'w', zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for path in entries:
            if not path.resolve().is_relative_to(payload):
                raise ValueError('License path escaped output')
            z.write(path, path.relative_to(payload).as_posix())
        z.writestr('profile/', b'')
    source = destination / f'AyuLite-{version}-source.zip'
    with zipfile.ZipFile(source, 'w', zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for name in names:
            z.write(root / name, name)
    for archive in [portable, source]:
        with zipfile.ZipFile(archive) as z:
            assert z.testzip() is None
    with zipfile.ZipFile(portable) as z:
        assert digest(z.read('AyuLiteRust.exe')) == digest(data)
        assert set(z.namelist()) == {p.relative_to(payload).as_posix() for p in entries} | {'profile/'}
        assert z.read('profile/') == b''
    with zipfile.ZipFile(source) as z:
        assert set(z.namelist()) == set(names)
    shutil.copyfile(exe, destination / 'AyuLiteRust.exe')
    artifacts = [destination/'AyuLiteRust.exe', portable, source]
    checks = {p.name: {'bytes': p.stat().st_size, 'sha256': digest(p.read_bytes())} for p in artifacts}
    (destination/'SHA256SUMS.txt').write_text(''.join(f"{checks[p.name]['sha256']}  {p.name}\n" for p in artifacts), encoding='ascii')
    result = {'version': version, 'source_commit': subprocess.check_output(['git','rev-parse','HEAD'],cwd=root).decode().strip(), 'files': checks, 'source_files':len(names), 'dependency_packages':count, 'crc_allowlist_and_empty_profile':True, 'ui_preview_excluded':True}
    (destination/'package-checks.json').write_text(json.dumps(result,indent=2)+'\n',encoding='utf-8')
    print(json.dumps(result))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, default=root/'target/release/ayulite-rust.exe')
    parser.add_argument('--out', type=Path, required=True)
    args = parser.parse_args()
    package(args.exe.resolve(), args.out.resolve())
