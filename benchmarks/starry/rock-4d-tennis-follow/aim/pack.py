"""Run from the task5 folder. No camera frames, logs, firmware or model weights."""
import hashlib
from pathlib import Path
import tarfile
import os

os.chdir(Path(__file__).resolve().parent.parent)
names=['aim/'+name for name in ['run.sh','track.py','policy.py','bench_ros.py','libdrive.so','detect']]
names += ['preview.py','guard_ready','env.sh','aim/replay.py','aim/replay.sh','aim/replay.jsonl']
manifest='aim/aim.sha256'
def sha(f):
    return hashlib.sha256(Path(f).read_bytes()).hexdigest()
Path(manifest).write_bytes(''.join(sha(f)+'  '+f+'\n' for f in names).encode())
with tarfile.open('aim.tar','w',format=tarfile.USTAR_FORMAT) as tar:
    for f in names+[manifest]:
        entry=tarfile.TarInfo(f)
        entry.size=Path(f).stat().st_size
        entry.mode=0o755 if f in ('aim/detect','guard_ready','aim/run.sh','aim/replay.sh') else 0o644
        with open(f,'rb') as body:
            tar.addfile(entry, body)
print(sha('aim.tar'))
