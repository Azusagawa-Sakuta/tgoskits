# ROCK 4D 双 USB 端口重连回归

本目录检查上层 UVC 和下层板载 Hub 子设备的生命周期。**根端口和下游 Hub 的对照、在流拔插 ESP32-C3 的组合实测均待完成。** 待 [#11](https://github.com/MF-B/tgoskits/pull/11) 合并后同步 `rk3576/integration`，在同一块板、同一镜像和同一次启动中完成三组实验。根端口状态机和 EP0 清理由 #11 负责。

## 1. 证据范围

上层摄像头为 Suyin `1e45:8022`，下层经 `1a40:0101` 连接 Espressif `303a:1001`。设备编号在枚举时分配，不能写死。以下程序只查询静止状态，图像仅在内存中解码。

### 1.1 历史记录

[旧镜像记录](receipts.txt) 包含同一会话 6 次状态读取、10 次重新打开和 6 轮并发的 432 帧、30 次静止查询。后两轮使用带超时保护的固件。当时没有记录持续取流中物理拔插 ESP32-C3 的过程，不能据此判定新回归通过。

### 1.2 离线检查

在本目录执行 `python3 -B verify.py` 复核旧记录。执行 `python3 -B -m unittest -v test_audit`，用合成日志验证 [audit.py](audit.py) 会拒绝断开后旧节点残留、错误地址、通信异常、取流停顿和不完整记录。两项检查均不连接设备。

### 1.3 已定位的软件路径

对比 #11 的根端口实现，第一处代码差异在连接变化位的处理。原下游 `HubDevice::changed_ports()` 清除 `C_CONNECTION` 后只看当前连接状态，快速拔插会保留旧 `Probed`。另一个问题是端口在寻址前就进入 `Probed`，寻址失败后不会重试。现在先交付旧设备移除事件，在下次扫描中复位新设备，待 `Core::connect_port()` 成功后才确认新拓扑。实板首次出现差异的阶段仍需按第 3 节记录。

`Core::detach_port()` 移除子树，跳过本轮扫描中已移除的 Hub，从子设备向父 Hub 释放未打开的设备。已打开的设备交由 USBFS 按旧设备标识断开，旧租约用代次隔离。USBFS 回收已删除节点的编号，在 2～127 内避开在线设备。失败的槽位或端点清理保留资源所有权，须同时核对内核告警。

下游插拔不产生根端口中断。尚未接入 Hub 中断端点时，`hub_poll_task()` 每 250 ms 仅将存在外部 Hub 的空闲主控排队，无外部 Hub 时休眠。原有刷新任务仍独占探测，设备打开期间也能发布移除。该轮询间隔会影响下游重连时延，不能把两条路径的全部时间差归因于摄像头。

## 2. 构建程序

在仓库根目录使用 Linux 和 AArch64 GNU 工具链。固定引用任务 6 的采集源码，复用其 libuvc、libusb 和 TurboJPEG 构建参数，避免两组摄像头测试条件不同。需在本地具备下列提交及 Cargo 源码缓存中的 `libusb1-sys 0.7.0` 和 `norm-uvc-src 0.3.0-nc`，也可用 `US`、`UV` 分别指定包目录。

### 2.1 摄像头与组合采集

任务 6 的 `build.sh` 固定编译同目录下的 `reopen.c`。第一个临时目录保留原程序，第二个目录仅替换编译入口，使用 [concurrent.c](concurrent.c) 和相同的 `frame.h` 解码 MJPEG。

```sh
set -eu
B="$PWD/benchmarks/starry/rock-4d-validation/dual-usb"
D=$(mktemp -d)
T=benchmarks/starry/rock-4d-validation/task6
rev=f8811933c706c06ba64094e482fe86da7c839161
mkdir "$D/task6" "$D/live"
git archive "$rev:$T" | tar -x -C "$D/task6"
export JPEG_DIR="$PWD/benchmarks/starry/orangepi-5-plus-uvc-rknn/rknn-yolov8-image/3rdparty/jpeg_turbo"
OUT="$D/reopen" bash "$D/task6/build.sh"
cp "$D/task6/build.sh" "$D/task6/frame.h" "$D/live/"
cp "$B/concurrent.c" "$D/live/reopen.c"
OUT="$D/concurrent" bash "$D/live/build.sh"
```

### 2.2 静止查询

[esp_status.c](../../rock-4d-tennis-follow/esp_status.c) 只选择匹配的 CDC 数据端点。组合程序固定调用 `./esp_status --get-status`，发送 `0x21`，检查 `0x91` 应答、XOR、状态、两个轮速及距离控制标志。保持底盘静止，停止其他 CDC 使用者，禁用电机供电并单独保证控制板供电，避免拔插同时导致整车复位。

```sh
aarch64-linux-gnu-gcc -static -O2 -Wall -Wextra -Werror \
    "$B/../../rock-4d-tennis-follow/esp_status.c" -o "$D/esp_status"
qemu-aarch64 "$D/esp_status" --selftest
sha256sum "$D/reopen" "$D/concurrent" "$D/esp_status"
```

## 3. 板端组合回归

同步集成分支并用 `cargo xtask starry build --preset rock-4d` 构建含两路主控的镜像。记录镜像与工具摘要、实际接线和完整内核日志。将三个程序传入板端新目录，赋予执行权限。各阶段执行 `cat /proc/bus/usb/devices` 与 `ls -l /dev/bus/usb/*` 保存描述符、端点和节点。当前 procfs 的 `Lev`、`Prnt`、`Port` 和速率使用固定值，物理路径需要用接线、主控总线、Hub 枚举和 xHCI 日志交叉确认。

### 3.1 同一摄像头的路径对照

先将摄像头直连上层根端口，再将同一摄像头移至下层 Hub，断开 ESP32-C3。两次分别执行 `./reopen`，按导出目录中任务 6 的 README 使用相同灰卡、照明和拔插顺序，保留 `root.log` 和 `hub.log`。每组都覆盖普通拔插、快速二次拔插、在流拔出、重连取帧。两个日志应分别通过主机检查。

```sh
python3 -B "$D/task6/verify.py" --log root.log
python3 -B "$D/task6/verify.py" --log hub.log
```

按同名 `RUN` 对齐两份日志，逐轮记录首次结果不同的阶段、原始日志行和相邻内核事件。总线号、设备号和 PID 应按各自路径核对，不直接逐字比较。失败时也要保留失败轮次及之前的成功记录。

| 对照阶段 | 需保存的证据 |
| --- | --- |
| 断开 | 端口变化、旧设备移除、`REMOVE` 旧编号消失、同 Hub 其他节点仍在 |
| 再枚举 | 复位、寻址、xHCI slot、VID/PID、`ENUM` 新编号和枚举耗时 |
| 控制与取流 | `uvc_open`、格式协商或流启动的首条错误，`EXIT` 状态和断开退出时间 |
| 画面恢复 | `ROUND` 首帧耗时、帧数、`RGB` 连续序号和换景差值 |

用户态节点消失只证明可见拓扑更新。槽位、地址、端点环及未完成传输是否释放，需要结合内核断开路径和诊断日志检查。若根端口先失败，单独保留该结果，不能将其归因于 Hub。

### 3.2 持续取流与下层拔插

恢复上层摄像头和下层 ESP32-C3，保持上层接线不变。在新的可写目录运行以下命令，使用 `tee` 保留程序输出并观察操作提示。另行保留内核和标准错误输出。每轮看到 `DUAL UNPLUG` 才拔出下层 USB 数据线，看到 `DUAL INSERT` 后接回同一口，共三轮。

```sh
./concurrent | tee events.log
```

程序在同一 UVC 流中请求 MJPEG 640 × 480、30 fps，完整解码首批 12 帧后启动查询线程。每次拔出均核对 sysfs 设备和旧 usbfs 节点消失，断开状态保留一秒。插回后要求同总线、新地址、旧节点不存在，重新打开 CDC 查询静止状态。拔出和插入各留 20 秒操作窗口，包含人工延迟。最后一次回复后继续取 12 帧再关闭流。

将 `events.log` 和 `frames.log` 一起取回主机，执行 `python3 -B "$B/audit.py" events.log frames.log`。每行 `DUAL` 记录动作、轮次、单调毫秒、摄像头、Hub、ESP 的总线与设备号。帧日志记录序号、解码完成毫秒和 RGB 总和。验收要求三次重新枚举、四次静止回复、断开窗口内仍有图像、帧序递增、相邻解码间隔不超过 1 秒并正常结束。该阈值用于识别停流，不保证无丢帧或实测达到 30 fps。
