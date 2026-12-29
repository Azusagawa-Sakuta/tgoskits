cd /tmp/r4t5 || exit 1
. /root/r4check/humble/ros-env.sh
export PYTHONPATH="$PWD/msgs/local/lib/python3.10/dist-packages:$PYTHONPATH"
export LD_LIBRARY_PATH="$PWD/msgs/lib:$LD_LIBRARY_PATH:/opt/rk3576-npu-demo"
export AMENT_PREFIX_PATH="$PWD/msgs:$AMENT_PREFIX_PATH"
export ROS_DOMAIN_ID=63 ROS_LOCALHOST_ONLY=1
