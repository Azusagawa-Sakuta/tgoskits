"""Exercise the deployed control callback in an isolated ROS domain, no USB.

The second process publishes previously recorded detections and observes
the resulting Twist messages. Its own timestamps model frame delivery.
"""
import json
import os
from pathlib import Path
import sys
import rclpy
from geometry_msgs.msg import Twist
from std_msgs.msg import String
import track
from preview import now, log

TOPIC = "/task5_replay/v6/detections"
if (os.getenv("ROS_LOCALHOST_ONLY"), os.getenv("ROS_DOMAIN_ID")) != ("1", "67"):
    raise SystemExit("local domain 67 required")
if len(sys.argv) != 2 or sys.argv[1] not in ("control", "source"):
    raise SystemExit("choose control or source")
track.ct = None


def source(node):
    samples = Path(__file__).with_name("replay.jsonl").read_text().splitlines()
    frames = {f["src"]: f for f in map(json.loads, samples)}
    pub = node.create_publisher(String, TOPIC, 1)
    seen = []

    def receive(v):
        seen.append((now(), v.linear.x, v.angular.z))
        log("twist", v=v.linear.x, w=v.angular.z)

    def wait(ms):
        end = now() + ms
        while now() < end:
            rclpy.spin_once(node, timeout_sec=.004)

    channel = TOPIC.rsplit("/", 1)[0] + "/requested_velocity"
    node.create_subscription(Twist, channel, receive, 20)
    until = now() + 9000
    while pub.get_subscription_count() != 1 or node.count_publishers(channel) != 1:
        if now() >= until:
            raise TimeoutError("missing peer")
        wait(25)
    wait(350)
    # Preserve the original sample identifiers and detector times separately.
    # Repeat each observation to let the confirmation and steering filters settle.
    order = (["noball1"]*5 + ["left1"]*7 + ["noball1"]*7 +
             ["right2"]*7 + ["noball1"]*7 + ["center"]*3 + ["midline"]*2 + ["closecenter"]*2 +
             ["ball1"]*3 + ["noball1"]*7 + ["center"]*7)
    for seq, name in enumerate(order, 1):
        f = frames[name]
        t = now()
        data = dict(id=seq, seq=seq, src="camera", capture_ms=t, detect_ms=t,
                    box=f["box"], score=f["score"])
        pub.publish(String(data=json.dumps(data)))
        log("replay", name=name, id=seq, original_id=f["original_id"], capture_ms=t,
            original_capture_ms=f["capture_ms"], original_detect_ms=f["detect_ms"])
        wait(105)
    # No end message. The controller has to stop on its own frame timeout.
    wait(500)
    batches, batch = [], []
    for msg in seen:
        if msg[1:] == (0., 0.):
            if not batch:
                raise AssertionError("unexpected idle stop")
            batches.append((batch, msg))
            batch = []
        else:
            batch.append(msg)
    assert len(batches) == 4 and not batch, seen
    for (segment, stop), direction in zip(batches, (1, -1, 0, 0)):
        assert len(segment) == 5 and all(v > 0 for _,v,w in segment), segment
        assert all((w*direction > 0 if direction else w == 0) for _,v,w in segment[1:]), segment
        diffs = [round(w * track.TRACK * track.SPEED / track.U) for _,v,w in segment]
        expected = {1:[0,2,4,5,5], -1:[0,-3,-6,-9,-10], 0:[0]*5}
        assert diffs == expected[direction], (diffs, direction)
        log("observed_stop", direction=direction, differences=diffs, last_speed_ms=segment[-1][0],
            stop_ms=stop[0], dt_ms=stop[0]-segment[-1][0])
    assert 290 <= seen[-1][0] - t < 400
    print("PASS left, right, two losses, center, near, silence, four observed stops, no USB")


rclpy.init(args=[])
node = rclpy.create_node("task5_v6_" + sys.argv[1], enable_rosout=False, start_parameter_services=False)
try:
    if sys.argv[1] == "source":
        source(node)
    else:
        try:
            track.control(node, TOPIC, "dry", 12)
        except RuntimeError as exc:
            if str(exc) != "tracking ended: frame_timeout":
                raise
            print("EXPECTED stop on frame timeout")
        else:
            raise AssertionError("timeout was not exercised")
finally:
    node.destroy_node()
    rclpy.shutdown()
