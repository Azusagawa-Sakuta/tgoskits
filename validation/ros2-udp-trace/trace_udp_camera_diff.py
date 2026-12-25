import bisect
import json
import statistics
from pathlib import Path

base = Path(r"validation\issue70-refined-30m\stability-30m-refined-mixed-udp\round-0001")

def ticks(name):
    out = []
    for line in (base / name).read_text().splitlines():
        if line.startswith("RB "):
            row = json.loads(line[3:])
            if row.get("event") == "tick":
                out.append((row["ns"], row["counts"]))
    return out

sender = ticks("w2-g0.log")
recv = ticks("w0-g0.log")
st = [t for t, _ in sender]
sv = [c[0][0] for _, c in sender]
print("sender ticks", len(sender), "receiver ticks", len(recv))
print("first", sender[:3], recv[:3])
print("last", sender[-2:], recv[-2:])
def interp(t):
    i = bisect.bisect_right(st, t) - 1
    if i < 0: return 0.0
    if i+1 >= len(st): return float(sv[i])
    return sv[i] + (sv[i+1]-sv[i]) * (t-st[i])/(st[i+1]-st[i])

ds = [(t, c[1][1] - interp(t)) for t, c in recv]
print("D range", round(min(d for _,d in ds),1), round(max(d for _,d in ds),1),
      "median", round(statistics.median(d for _,d in ds),1), "end", round(ds[-1][1],1))
w = 20
smooth = [statistics.mean(d for _, d in ds[max(0,i-w):i+w+1]) for i in range(len(ds))]
prev = smooth[0]
print("start smooth", round(prev,2))
for i in range(0, len(ds), 50):
    if abs(smooth[i]-prev) > 0.5:
        print("change", round(ds[i][0]/1e9,1), round(prev,2), "->", round(smooth[i],2),
              "recv", recv[i][1][1][1] if isinstance(recv[i][1][1], list) else recv[i][1][1])
    prev = smooth[i]
print("min smooth", round(min(smooth),2), "at", round(ds[smooth.index(min(smooth))][0]/1e9,1))
