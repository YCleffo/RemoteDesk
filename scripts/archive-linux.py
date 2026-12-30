"""Create the same Linux ownership and access modes on all build hosts."""
from pathlib import PurePosixPath
import sys
import tarfile


def release_entry(entry):
    if not (entry.isdir() or entry.isfile()):
        raise ValueError('Expected regular release files and directories')
    entry.uid = entry.gid = 0
    entry.uname = entry.gname = 'root'
    entry.mode = 0o755 if entry.isdir() or PurePosixPath(entry.name) == PurePosixPath('server') else 0o644
    return entry


if __name__ == '__main__':
    stage, output = sys.argv[1:]
    with tarfile.open(output, 'x:gz', format=tarfile.USTAR_FORMAT) as archive:
        archive.add(stage, arcname='.', filter=release_entry)
