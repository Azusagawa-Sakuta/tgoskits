"""Create a local Annex B IDR sequence from twelve distinct, synthetic I420 frames."""
from pathlib import Path
import hashlib
import subprocess
import re

width, height, count = 320, 192, 12
raw = bytearray()
for f in range(count):
    for y in range(height):
        for x in range(width):
            inside = (x - 26 - f * 23)**2 + (y - 90)**2 < 20**2
            raw.append(232 if inside else 16 + ((x//8 + y//8*2 + f*3)*7 % 180))
    for bias in (24, 128):
        for y in range(height//2):
            raw.extend(bytes(32 + (x//16*17 + y//8*11 + bias + 7*f) % 192
                             for x in range(width//2)))

cmd = ["x264","--input-csp","i420","--input-res","320x192","--fps","24",
       "--frames",str(count),"--threads","1","--cpu-independent","--no-asm",
       "--profile","baseline","--preset","veryfast","--keyint","1","--no-cabac",
       "--slices","1","--qp","26","--no-psy","--no-deblock",
       "--output","-","-"]
# x264 emits repeated parameter sets for Annex B by default.
encoded = subprocess.run(cmd,input=raw,stdout=subprocess.PIPE,check=True).stdout
nals = [n for n in re.split(b'\\x00\\x00\\x00?\\x01',encoded) if n and (n[0]&31)!=6]
assert [n[0]&31 for n in nals] == [7,8,5]*count
assert all(nals[i:i+2] == nals[:2] for i in range(0,len(nals),3))
clip=b"".join(b"\0\0\0\1"+n for n in nals)
Path("clip.h264").write_bytes(clip)
print("SPS",nals[0].hex(),"PPS",nals[1].hex(),"bytes",len(clip),"sha256",hashlib.sha256(clip).hexdigest())
