"""Two loopback ROS 2 nodes. No direct device writes in the vision process.
Only live camera data enters this node. No file/replay input mode.
"""
import json
import sys
import math
import os
import time
import rclpy
from std_msgs.msg import String
from preview import log, now

SPEED = 22
# Set points from the reference firmware, not measured velocities.
U = math.pi * .062 * (1.5 * SPEED) / 60
TRACK = .160

def vision(node, topic, tag, mode):
    pub=node.create_publisher(String,topic,1)
    deadline=now()+12000
    while pub.get_subscription_count()!=1:
        if now()>=deadline:
            raise TimeoutError("missing unique controller")
        rclpy.spin_once(node,timeout_sec=.02)
    time.sleep(.24)
    log("vision_ready",pid=os.getpid(),topic=topic)
    sent=0
    try:
        for raw in sys.stdin:
            rec=json.loads(raw)
            if rec=={"src":"camera_gap"}:
                pub.publish(String(data=raw))
                log("camera_gap",after_id=sent)
                continue
            if set(rec)!={"src","capture_ms","detect_ms","score","box","seq"} or rec["src"]!="camera":
                raise ValueError("not a camera detection")
            sent+=1
            rec.update(id=sent)
            pub.publish(String(data=json.dumps(rec,allow_nan=False)))
            log("sent",**rec)
        if not sent: raise ValueError("no frames")
    finally:
        pub.publish(String(data='{"end":true}'))
        log("end",sent=sent)
        time.sleep(.16)
