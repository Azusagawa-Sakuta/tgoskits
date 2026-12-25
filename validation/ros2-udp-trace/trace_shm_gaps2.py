import bisect
import json
import statistics
from pathlib import Path

base = Path(r"validation\shm-10proc-soak-30m\shm-10proc-soak-30m\round-0001")

def ticks(name):
    rows = []
    for line in (base / name).read_text().splitlines():
        if line.startswith("RB "):
            row = json.loads(line[3:])
            if row.get("event") == "tick":
                rows.append((row["ns"], row["counts"][0][0], row["counts"][0][1]))
    return rows

imu = ticks("w1-g0.log")
est = ticks("w4-g0.log")
print("interval us imu", round(statistics.median([b[0]-a[0] for a,b in zip(imu,imu[1:])])/1e3, 1),
      "estimate", round(statistics.median([b[0]-a[0] for a,b in zip(est,est[1:])])/1e3, 1))
times = [t for t,_,_ in imu]
sent = [c for _,c,_ in imu]
print("imu final", imu[-1], "est final", est[-1])

def interp_sent(t):
    i = bisect.bisect_right(times, t) - 1
    if i < 0:
        return 0.0
    if i + 1 >= len(times):
        return float(sent[i])
    t0,t1 = times[i], times[i+1]
    return sent[i] + (sent[i+1]-sent[i]) * (t - t0)/(t1-t0)

ds = []
for t, recv, _ in est:
    ds.append((t, recv - interp_sent(t), recv))
print("D sample: first10", [(round(t/1e9,2), round(d,1)) for t,d,_ in ds[:10]])
vals = [d for _,d,_ in ds]
print("D min/max/median", round(min(vals),1), round(max(vals),1), round(statistics.median(vals),1))
# Track local minimum and half-second smoothed minimum.
smoothed = []
w = 20
for i in range(len(ds)):
    a = max(0, i-w); b = min(len(ds), i+w+1)
    avg = statistics.mean(d for _,d,_ in ds[a:b])
    smoothed.append(avg)
minimo = min(smoothed)
print("smoothed min", round(minimo,2), "final", round(smoothed[-1],2), "start", round(smoothed[0],2))
# print time every 100 ticks where smoothed value drops by > 0.3 from previous window
prev = smoothed[0]
for i in range(0,len(ds),50):
    if abs(smoothed[i]-prev) > 0.4:
        print("change", round(ds[i][0]/1e9,1), round(prev,2), "->", round(smoothed[i],2), "recv", ds[i][2])
    prev = smoothed[i]
print("last10", [(round(t/1e9,1), round(d,1)) for t,d,_ in ds[-10:]])
