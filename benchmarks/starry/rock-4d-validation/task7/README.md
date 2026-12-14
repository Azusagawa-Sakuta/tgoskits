# ROCK 4D 双模型提交时序

两个进程分别打开 RKNPU 设备并运行不同模型时，会发生设备竞争。需核对并发输出与单跑基线是否一致，区分用户态调用重叠、内核等待和硬件实际执行。

## 1. 验证结果

实测使用 RK3576 上的 ChenlongOS。以下记录采自当时的板端环境，离线程序只读取归档文件。

### 1.1 实测记录

两轮并发共 1,680/1,680 帧一致，未返回忙。首轮 A、B 分别为 8.826、263.226 帧/秒，P95 分别为 117.139、6.224 毫秒。用户态调用重叠，保留的驱动记录显示同步提交串行，无法据此认定两核并行执行。

### 1.2 离线复核

进入本目录执行 `python3 -B verify.py`，可核对[实测数据](duala.txt)。离线脚本检查每帧比较标记、调用重叠与已记录的内核窗口。保存的是比较结果，重算输出需要模型、输入与运行库。

## 2. 实板复现

让不同打开实例共享设备级提交锁。固定模型、输入与核心分配，对照单独运行和同时运行的吞吐、P95 延迟、返回忙次数、用户态及驱动时间戳。

### 2.1 环境准备

使用本板 RKNN 2.3.2，编译时提供匹配的 `rknn_api.h`。A 使用原卡 `/opt/rk3576-npu-demo` 下的测试模型、input.ppm 和 librknnrt.so。B 使用 [RK3576 MobileNet V1](https://github.com/airockchip/rknn-toolkit2/blob/42aa1d426c0a9e0869b6374edba009f7208a1926/rknpu2/examples/rknn_api_demo/model/RK3576/mobilenet_v1.rknn)，在工作目录命名为 mobile.rknn。A 与 B 每帧核对 3,588,000 和 2,002 字节。

### 2.2 操作步骤

在本目录编译，将产物放入新的板端测试目录，先建立两份参考输出，再运行并发对照。

```sh
# Host
aarch64-linux-gnu-gcc -O2 -Wall -Wextra -Werror -std=gnu11 -rdynamic \
  -I"$RKNN_INCLUDE" bench.c -ldl -o bench

# Board, new working directory containing bench and mobile.rknn
export LD_LIBRARY_PATH=/opt/rk3576-npu-demo:/opt/ros2-loopback/lib
./bench A 1 1 refa - 0 1
./bench B 2 1 refb - 0 1
./bench A 1 40 newsa - 0 0 > newsa.txt
./bench B 2 800 newtb - 0 0 > newtb.txt
for name in dual confirm; do
    ./bench A 1 40 "${name}a" "${name}b" 0 0 > "${name}a.txt" &
    a=$!
    ./bench B 2 800 "${name}b" "${name}a" 0 0 > "${name}b.txt" &
    b=$!
    wait "$a" && wait "$b" || exit 1
done
```

命令假定板端可直接运行交叉编译的程序，原实验用 `/opt/ros2-loopback/lib/ld-linux-aarch64.so.1 --library-path /opt/rk3576-npu-demo:/opt/ros2-loopback/lib` 显式加载。两轮均关闭重试。R 行依次为迭代号、输入开始、运行开始、运行结束、获取输出结束、输出字节数和是否一致。时间单位为 ns，负迭代为预热。用户态运行重叠 1064.825 和 1073.880 ms。内核串口有丢行，测量段分别保留 1832/3600、1836/3600 个提交窗口，复核仅覆盖保留的窗口。未验证两个核心同时执行不同模型。
