"""Without a camera, ROS or motor interface: use the deployed detection rules."""
import math
from approach import compare, verify, pick
from policy import Tracker, RELEASE_STEER, forward_x, correction

def frame(i,x=.5,h=.10,score=.93,dt=100,cy=.5):
    return dict(id=i,seq=3*i,src="camera",capture_ms=dt*i,detect_ms=dt*i+min(105,dt)-1,
                box=[x-.375*h,cy-.5*h,x+.375*h,cy+.5*h],score=score)

def step(g,f):
    r=g.decide(f,f["detect_ms"]+1)
    op,why,a,b=r
    if op in ("start","update"):
        assert 12<=a<=24 and 12<=b<=24 and abs(a-b)<=10 and g.active
        if op=="start": assert a==b==24
        else:
            assert max(a,b)<=22
            if abs(a-b)>4: assert max(a,b)==22
            else: assert min(a,b)>=17
            assert (a-b)*g.error>=0
            if abs(g.error)<RELEASE_STEER: assert a==b
    else: assert not (a or b)
    return r

for dt in (65,107,130):
    g=Tracker(300,pick)
    starts=updates=stops=0
    for i in range(1,5000):
        x=[.5,.29,.33,.4,.45,.5,.58,.68,.73,.55][(i//12)%10]
        r=step(g,frame(i,x,dt=dt))
        starts+=r[0]=="start"
        updates+=r[0]=="update"
        stops+=r[0]=="stop"
        if g.done: break
    assert g.done and g.reason=="time_limit" and starts==stops==1 and updates>2100
    print("PASS 300s with fresh inputs",dt,"ms/frame, one initial start,",updates,"updates, stop on timeout")

g=Tracker(300,pick)
for i in range(1,101):
    assert step(g,frame(i,score=.01))[0]=="idle" and not g.active
assert [step(g,frame(i))[0] for i in range(101,104)]==["confirm","confirm","start"]
assert step(g,frame(104,h=.37))[:2]==("stop","near")
for i in range(105,115):
    assert step(g,frame(i,h=.33))[1]=="near"
assert [step(g,frame(i,h=.27))[0] for i in range(115,118)]==["confirm","confirm","start"]
print("PASS empty startup, delayed acquisition, arrival hysteresis and reacquisition")

def running():
    g=Tracker(300,pick)
    for i in range(1,7): step(g,frame(i,forward_x(.075)))
    assert g.active
    return g
for x in (.17,.33,forward_x(.075),.66,.86):
    g=running()
    print("offset test",x,[step(g,frame(i,x))[2:] for i in (7,8,9)])
    if x==forward_x(.075): assert g.delta==0
    else: assert (x-forward_x(.075))*g.delta>0
    assert step(g,frame(10,forward_x(.075)))[2:]==(20,20)
g=running()
assert step(g,frame(7,score=.05))[0]=="hold"
assert step(g,frame(8))[0]=="update"
assert step(g,frame(9,score=.05))[0]=="hold"
assert step(g,frame(10,score=.05))[:2]==("stop","lost")
g=running()
assert step(g,frame(7,score=.05))[0]=="hold"
assert g.tick(942)[:2]==("stop","lost")
assert running().tick(890)[:2]==("stop","frame_timeout")
assert running().decide({"src":"camera_gap"},755)[:2]==("stop","camera_gap")
assert step(running(),frame(6))[:2]==("stop","order")
assert step(running(),frame(7,h=.66))[:2]==("stop","near")
assert step(running(),frame(7,score=math.nan))[:2]==("stop","invalid")
print("PASS single miss, sustained loss, timeout, camera fault, order, arrival and invalid inputs")

for sign in (-1,1):
    assert correction(sign*.018, sign*.018, 0, 107, 0) == 0
    assert correction(sign*.018, sign*.018, 0, 107, sign) == sign
    assert correction(sign*.03, sign*.03, 0, 107, 0) == sign
    assert correction(sign*.06, sign*.06, -sign*.05, 107, sign*3) == 0
    assert correction(sign*.20, sign*.20, 0, 107, -sign*4) == sign
    g=running()
    for i in range(7,16):
        before=g.delta
        step(g,frame(i,forward_x(.075)+sign*.21))
        assert g.delta*sign>0 and abs(g.delta)<=abs(before)+2
    assert g.delta==6*sign
    step(g,frame(16,forward_x(.075)))
    assert g.delta==0
print("PASS steering deadband, hysteresis, lead, rate limit and recenter")

verify(compare())

# Sweep stable offsets on both sides, including the original four-level cap.
for sign in (-1, 1):
    curve=[]
    for px in range(0,421):
        x=forward_x(.075)+sign*px/1000.
        g=running()
        for i in range(7,17):
            before=g.delta
            _,_,a,b=step(g,frame(i,x))
            assert 0 <= sign*g.delta <= 10 and abs(g.delta) <= abs(before)+3
            if px<=160: assert abs(g.delta)<=4
        curve.append(abs(g.delta))
    assert curve==sorted(curve) and set(curve)==set(range(11))
    assert [curve[p] for p in (0,60,120,200,300,420)] == [0,2,3,6,8,10]
    assert step(g,frame(17,forward_x(.075)+sign*.09))[2:]==(20,20)
    assert step(g,frame(18,forward_x(.075)))[2:]==(20,20)
    g=running()
    for i in range(7,13): step(g,frame(i,forward_x(.075)+sign*.405))
    assert g.delta==10*sign
    step(g,frame(13,forward_x(.075)-sign*.405))
    assert g.delta==-sign
    assert step(g,frame(14,score=.01))[0]=="hold"
    assert step(g,frame(15,score=.01))[:2]==("stop","lost")
print("PASS 842 stable offsets, fast recenter, crossing, loss in turn")

from turns import compare_turns, verify_turns
verify_turns(compare_turns(pick))
