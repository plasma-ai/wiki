"""Check that a wheel or source distribution ships every license in the checkout."""

from __future__ import annotations

import sys
import tarfile
import tomllib
import zipfile
from pathlib import Path

# An explicit license-files list disables maturin's search for root licenses.
required = {
    'THIRD-PARTY-NOTICES.txt',
    'licenses/compiler-builtins/LICENSE.txt',
    'licenses/compiler-builtins/libm/LICENSE.txt',
    'licenses/musl/COPYRIGHT',
    'licenses/rust/COPYRIGHT-library.html',
}
for path in Path().iterdir():
    if (
        path.name.startswith(('LICENSE', 'LICENCE', 'COPYING', 'NOTICE', 'AUTHORS'))
        and path.is_file()
    ):
        required.add(path.name)

# Expand each glob in the checkout. One archive member cannot stand in for
# all the files a pattern like LICENSE* matches.
with Path('pyproject.toml').open('rb') as manifest:
    patterns = tomllib.load(manifest)['project']['license-files']
expected = set()
for pattern in patterns:
    matches = {path.as_posix() for path in Path().glob(pattern) if path.is_file()}
    if not matches:
        sys.exit(f'::error::license-files pattern {pattern!r} matches no files')
    expected.update(matches)
if unlisted := required - expected:
    sys.exit(f'::error::license-files lacks {", ".join(sorted(unlisted))}')

archive = Path(sys.argv[1])
if archive.suffix == '.whl':
    with zipfile.ZipFile(archive) as wheel:
        names = {
            name.split('.dist-info/licenses/', 1)[1]
            for name in wheel.namelist()
            if '.dist-info/licenses/' in name
        }
else:
    # The sdist nests every path under its top folder.
    with tarfile.open(archive) as sdist:
        names = {item.name.partition('/')[2] for item in sdist if item.isfile()}
if missing := expected - names:
    sys.exit(f'::error::{archive.name} lacks {", ".join(sorted(missing))}')
print(f'{archive.name} ships {", ".join(sorted(expected))}')
