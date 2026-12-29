"""Real-time forward tracking. No USB access. Positive pairs below are forward magnitudes."""
from math import exp, isfinite

# Proportional image servo with a filtered center, as in Josh Newans' ROS 2
# ball_tracker and NVIDIA JetBot object_following. See the local design notes.
NEAR = .36
RELEASE = .31
ENTER = .024  # 15.4 pixels at 640 wide
RELEASE_STEER = .012
FILTER_MS = 68
MAX_DIFF = 10
# (normalized box width, center x) measured on the vehicle centerline.
REFERENCE = ((.08687, .53994), (.10237, .49580), (.16646, .46137))

def clamp(x, lo, hi):
    return min(hi, max(lo, x))


def forward_x(width):
    """Interpolate the vehicle centerline in the camera, never extrapolate."""
    for (far, a), (near, b) in zip(REFERENCE, REFERENCE[1:]):
        if width <= near:
            return a + (b-a)*clamp((width-far)/(near-far), 0., 1.)
    return REFERENCE[-1][1]


def correction(error, filtered, change, dt, previous):
    """Signed wheel difference. Positive means a right turn.

    Filter noise before engagement. Shrink an existing correction as soon as
    the ball closes on the center. Do not steer across it on a prediction.
    """
    side = 1 if error >= 0 else -1
    continuing = previous*side > 0
    magnitude = min(abs(error), abs(filtered))
    if magnitude < (RELEASE_STEER if continuing else ENTER):
        return 0
    # Look ahead by roughly one capture-to-actuator delay. Cap lead for fast
    # target changes, where two observations are a poor velocity estimate.
    trend = change*side / dt if 45 <= dt <= 210 else 0.
    predicted = magnitude + clamp(110*trend, -.14, .035)
    if predicted < RELEASE_STEER:
        return 0
    # Preserve the first four levels and extend the curve out to the edge.
    # A prediction alone cannot engage a tight turn near the centerline.
    steps = 1 + int(max(0., predicted - ENTER) / .035)
    if magnitude < .164:
        steps = min(4, steps)
    # A ball already close to an edge can leave the frame in a few updates.
    # Use faster entry there, never hold a large differential across a crossing.
    ramp = 3 if magnitude >= .30 else 2 if magnitude >= .164 else 1
    limit = 1 if previous and not continuing else abs(previous) + ramp
    return side*min(steps, limit, MAX_DIFF)


class Tracker:
    def __init__(self, seconds, pick):
        if seconds not in (12, 300):
            raise ValueError("duration")
        self.pick = pick
        self.duration = seconds * 1000
        self.first = self.until = self.cap = self.seq = self.idx = 0
        self.active = self.done = self.near = False
        self.ready_at = self.good = self.clear = self.delta = 0
        self.error = self.filtered = 0.0
        self.last_good = self.last_seen = self.misses = 0
        self.reason = "waiting"

    def stop(self, cause, end=False):
        self.good = self.delta = self.clear = self.misses = 0
        self.done = end
        op = "stop" if self.active or end else "idle"
        self.active = False
        self.reason = cause
        return op, cause, 0, 0

    def tick(self, t):
        if not self.done and self.first:
            if t >= self.until:
                return self.stop("time_limit", True)
            if t-self.cap >= (290 if self.active else 780):
                return self.stop("frame_timeout", True)
            if self.active and self.misses and t-self.last_seen>=242:
                self.ready_at=t+300
                return self.stop("lost")
            if t-self.cap >= 290: self.good = 0
        return "idle", "waiting", 0, 0

    def decide(self, msg, t):
        op = self.tick(t)
        if self.done or op[0]=="stop": return op
        try:
            if msg.get("end") is True:
                return self.stop("stream_end", True)
            if msg.get("src") == "camera_gap":
                self.ready_at = t+400
                return self.stop("camera_gap")
            i, seq, cap, det = (msg[k] for k in ("id","seq","capture_ms","detect_ms"))
            if (msg["src"]!="camera" or not all(type(k)==int and k>0 for k in (i,seq,cap,det))
                    or i<=self.idx or seq<=self.seq or cap<=self.cap or not cap<=det<=t):
                return self.stop("order", True)
            if not self.first:
                if i!=1 or t-cap>280: return self.stop("initial_stale", True)
                self.first, self.until = cap, cap+self.duration
            jump = i != self.idx+1
            self.idx, self.seq, self.cap = i, seq, cap
            box, score = msg["box"], msg["score"]
            if (type(box)!=list or len(box)!=4 or
                not all(type(x) in (int,float) and isfinite(x) for x in [score]+box)):
                return self.stop("invalid", True)
            choice=self.pick(box,score)[0]
            if choice=="invalid": return self.stop("invalid",True)
        except (KeyError, TypeError, AttributeError, ValueError, OverflowError):
            return self.stop("invalid",True)
        if jump or t-cap>=210 or t-det>=95:
            self.ready_at=t+350
            return self.stop("stale")
        x,y,u,v=box
        size=max(u-x,v-y)
        # Never filter the stop signal. A tall or wide clipped box may be close.
        if choice != "lost" and (size >= NEAR or (self.near and size >= RELEASE)):
            self.near=True
            return self.stop("near")
        if choice=="lost" or u-x<.045 or v-y<.06:
            # One missed result may be a blur. Do not transmit or renew a speed
            # on that frame. A second miss or the age limit sends STOP.
            self.misses+=1
            if self.active and self.misses==1 and t-self.last_seen<170:
                return "hold","uncertain",0,0
            clear=self.clear+1
            if self.active: self.ready_at=t+350
            op=self.stop("lost")
            self.clear=clear
            if clear>=4: self.near=False
            return op
        self.clear=0
        self.misses=0
        self.near=False
        error=(x+u)/2-forward_x(u-x)
        dt=cap-self.last_good
        shift=error-self.error
        self.last_seen=t
        # Use a time constant instead of a fixed frame rate. Reset on crossing,
        # then immediately reduce steering when the ball moves toward center.
        old=self.filtered
        alpha=exp(-dt/FILTER_MS) if 0<dt<=210 and self.good and old*error>0 else 0.
        self.filtered=alpha*old+(1.-alpha)*error
        wanted=correction(error,self.filtered,shift if self.good else 0.,dt,self.delta)
        choice="center" if not wanted else ("left" if wanted<0 else "right")
        self.error,self.last_good=error,cap
        if not self.active:
            if t < self.ready_at or self.until-t<650 or score<.60:
                return self.stop("wait")
            if dt>210 or abs(shift)>.135: self.good=0
            self.good+=1
            if self.good<3: return "confirm",choice,0,0
            self.active=True
            self.delta=0
            # A short simultaneous start avoids the previous left-only yaw.
            return "start",choice,24,24
        if self.until-t<75: return self.stop("time_limit",True)
        # Keep a small forward speed on both sides. No pivot, reverse or steering latch.
        self.delta=wanted
        base=19 if size>=.27 or abs(error)>.32 else 20
        # Above four steps tighten the arc by slowing the inside wheel.
        # Keep the existing outside limit and never reverse either wheel.
        outer=min(22,base+(abs(self.delta)+1)//2)
        inner=outer-abs(self.delta)
        a,b=(outer,inner) if self.delta>=0 else (inner,outer)
        return "update",choice,a,b
