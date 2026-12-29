"""Board-only tracking. Reads real camera frames from the companion producer."""
import ctypes as ct
import json
import os
import re
import sys
import time
import rclpy
from geometry_msgs.msg import Twist
from std_msgs.msg import String
from preview import log,now,pick
from policy import Tracker
from bench_ros import vision, U, TRACK, SPEED


def control(node,topic,mode,seconds):
    real=mode=="enabled"
    gate=Tracker(seconds,pick)
    vel=topic.rsplit("/",1)[0]+"/requested_velocity"
    pub=node.create_publisher(Twist,vel,1)
    opened=armed=False
    drv=None

    def emit(op,why,left=0,right=0):
        msg=Twist()
        msg.linear.x=(left+right)*U/(2*SPEED)
        msg.angular.z=(right-left)*U/(TRACK*SPEED)
        pub.publish(msg)
        log("command",event=op,reason=why,id=gate.idx,capture_ms=gate.cap,
            s0=-left,s1=-right,v=msg.linear.x,w=msg.angular.z,usb_enabled=real)

    def send(op,why,left,right):
        nonlocal armed
        if op=="stop":
            log("decision_stop",id=gate.idx,active=armed,reason=why)
            if real and armed and drv.follow_brake()!=0:
                raise RuntimeError("STOP failed")
            armed=False
            emit("stop",why)
        elif op in ("start","update"):
            if (op=="start")==armed or node.count_publishers(topic)!=1:
                raise RuntimeError("output or source mismatch")
            if op=="start": log("decision_start",id=gate.idx,action=why)
            if real:
                rc=drv.follow_send(left,right,gate.cap,int(op=="start"))
                if rc<0: raise RuntimeError("unhealthy drive or expired frame")
                if rc>0: return
            armed=True
            emit(op,why,left,right)

    def receive(message):
        if gate.done: return
        if os.path.exists("aim/quit"): raise RuntimeError("manual stop")
        data=json.loads(message.data)
        first=not gate.first
        result=gate.decide(data,now())
        if first and gate.first:
            if real and drv.follow_clock(gate.first)!=0: raise RuntimeError("clock rejected")
            log("window",first=gate.first,cutoff=gate.until)
        send(*result)
        log("frame",id=data.get("id"),op=result[0],why=result[1])

    try:
        if real:
            drv=ct.CDLL("./aim/libdrive.so")
            drv.follow_send.argtypes=[ct.c_int,ct.c_int,ct.c_longlong,ct.c_int]
            drv.follow_clock.argtypes=[ct.c_longlong]
            for key in ("follow_open","follow_close","follow_brake"):
                getattr(drv,key).argtypes=[]
            if drv.follow_open()!=0: raise RuntimeError("device busy")
            opened=True
        node.create_subscription(String,topic,receive,1)
        log("controller_ready",pid=os.getpid(),topic=topic,velocity=vel,mode=mode,policy="v6")
        expires=now()+18000
        while not gate.done:
            rclpy.spin_once(node,timeout_sec=.007)
            if gate.done: break
            if not gate.first and now()>expires: raise TimeoutError("no camera input")
            send(*gate.tick(now()))
        log("finish",reason=gate.reason,first=gate.first,until=gate.until)
        if gate.reason!="time_limit": raise RuntimeError("tracking ended: "+gate.reason)
    finally:
        mask=drv.follow_close() if opened else 0
        if armed: emit("stop","cancel")
        if opened: log("usb_final",rpm_seen_mask=mask)
        if mask<0: raise RuntimeError("final check failed")
        time.sleep(.08)


if __name__=="__main__":
    role,tag,mode,duration=sys.argv[1:]
    if not (role in ("control","vision") and mode in ("dry","enabled") and
            (duration=="300" or (duration=="12" and mode=="dry")) and
            re.fullmatch("[a-z][a-z0-9]{1,18}",tag) and
            os.environ.get("ROS_LOCALHOST_ONLY")=="1" and os.environ.get("ROS_DOMAIN_ID")=="66"):
        raise SystemExit(2)
    topic="/task5_follow/"+tag+"/detections"
    rclpy.init(args=[])
    node=rclpy.create_node("ball_"+role,enable_rosout=False,start_parameter_services=False)
    try:
        if role=="vision": vision(node,topic,tag,mode)
        else:
            try: control(node,topic,mode,int(duration))
            finally:
                with open("aim/quit","w") as out: out.write(tag)
    finally:
        node.destroy_node()
        rclpy.shutdown()
