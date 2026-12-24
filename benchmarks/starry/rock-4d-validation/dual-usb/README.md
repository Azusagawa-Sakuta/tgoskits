# ROCK 4D 双 USB 端口重连回归

**2026 年 12 月 23 日，ROCK 4D 上层相机持续取流时，下层 ESP32-C3 连续重连 3 次，802 帧全部解码成功。** 同次启动还验证了上层相机取流中拔出、接回和独立重开。两台设备均使用原口，只发送 `GET_STATUS`。

内核从内存启动，代码版本 `84981d019`，SHA-256 为 `890459b47b76b38ea0c8c72b2ea57e4eac0e124909b7297b8089e9a1b59f4835`。已同步 `rk3576/integration` 的 `a4dbc4460`，含 [#11](https://github.com/MF-B/tgoskits/pull/11) 的根端口与 EP0 清理及 [#56](https://github.com/MF-B/tgoskits/pull/56) 的断开通知修复。

## 1. 证据范围

[枚举和节点摘录](reconnect/dec23/usb.txt)显示，上层相机 `1e45:8022` 位于总线 001，下层 ESP32-C3 `303a:1001` 经总线 002 的 `1a40:0101` Hub 端口 1 接入。[连续查询 6 次及独立打开 10 次](reconnect/dec23/stationary.txt)均收到正确应答，耗时 5～8 ms，两路轮速均为 0。

下表取自同一次运行的[通信记录](reconnect/dec23/events.txt)和[逐帧记录](reconnect/dec23/frames.txt)。每次旧节点消失后才允许插入。上层相机和 Hub 均保持原编号，取流序号连续，帧间隔最大 81 ms。重连前 1 次及重连后 3 次查询全部通过。

| 下层设备号 | 断开期间有效帧 | Hub 检测连接至 xHCI 识别 | 确认新节点至下一帧 | CDC 收发 |
| --- | ---: | ---: | ---: | ---: |
| 007 → 008 | 113 | 181.600 ms | 59 ms | 6 ms |
| 008 → 009 | 113 | 182.311 ms | 5 ms | 5 ms |
| 009 → 010 | 113 | 182.979 ms | 56 ms | 6 ms |

断开期间按 `REMOVED` 至 `INSERT` 统计。识别耗时取串口的 `Port 1 connection changed: true` 至 `xHCI slot 2: 303a:1001 Full`。三次均重新配置父槽 1，复用槽 2，端点 `01/81` 收发正常。此前三次尝试分别遇到调试串口中断、20 秒内未确认新节点、90 帧后出现无效 MJPEG，均未计入表中。

[上层取流中拔出](reconnect/dec23/root.txt)时，DCI 7 中断传输报告 `Stopped`。最后有效帧与旧节点消失相隔 33 ms，采集进程随后 21 ms 退出。相机由 `001/002` 变为 `001/003`，新节点确认后 423 ms 取得新画面，恢复和重开各解码 12 帧。下层仍为 `002/010`。此次未复现旧节点残留，实板数据不能证明每块 DMA 缓冲区均已释放。

### 1.1 历史记录

[12 月 15 日合并前对照](reconnect/README.md)中下层重连 3 次，上层严格解码 510 帧。两次实测使用不同内核，分开统计。

[早期实板记录](board-b/README.md)中，严格采集曾两次因无效 MJPEG 提前退出，记录拒帧的会话中有 5/970 帧解码失败。[固定接线复测](board-q/README.md)记录了命令环槽位复用、等时请求完成顺序两项修正和独立打开 CDC 的结果。本次使用修正后的内核和下文链接的采集配置，历史数据分开统计。

[旧镜像记录](receipts.txt) 包含同一会话 6 次状态读取、10 次重新打开和 6 轮并发的 432 帧、30 次静止查询。后两轮使用带超时保护的固件。当时没有记录持续取流中物理拔插 ESP32-C3 的过程，不能据此判定新回归通过。

### 1.2 离线检查

在本目录用 Linux、Python 3 和 GCC 执行下列命令，均无需连接设备。

```sh
python3 -B audit.py reconnect/dec23/events.txt reconnect/dec23/frames.txt
python3 -B verify.py
python3 -B check_board.py
python3 -B -m unittest -v test_audit test_cleanup
```

第一条命令应得到 `frames=802 max_gap_ms=81 reattachments=3 stationary_replies=4 decode_rejects=0 sequence_gaps=0`。上层相机恢复使用[同一版本的采集校验器](reconnect/README.md#离线复核)。第二、三条命令分别复核旧记录和早期实板数据。最后一条命令运行两组模拟测试。

- [日志测试](test_audit.py) 验证 [audit.py](audit.py) 可拒绝旧节点残留、错误地址、通信异常、拒帧计数错误、取流停顿和不完整记录。
- [清理测试](test_cleanup.py) 使用临时目录模拟 USB 节点和状态查询程序，替换 UVC 与解码器接口，检查一次成功和 11 种故障中的资源释放顺序，覆盖工作线程启动查询失败、等待回车时相机出错和停止流失败等情况。模拟只验证用户态控制流程。

### 1.3 已定位的软件路径

12 月 23 日同步集成分支后，在仓库根目录执行 `cargo xtask test --since a4dbc4460`。21 个软件包通过，其中 `crab-usb` 默认配置 98 项、`libusb` 配置 9 项。另在 AArch64 QEMU 中验证了 267 项内核测试。新回归覆盖两种故障。

- 端口 1 持续复位或寻址失败时，`PortScan` 在尝试前移动轮询起点。端口 1、4 同时等待的 16 轮中两者交替入选，每轮只有一个设备使用默认地址 0。
- 端口 1 清理失败后，`Core` 保留故障资源，后续仅扫描移除事件。端口 2 再拔出时单独通知 USBFS，之后三次轮询均无重复通知，不重试旧槽清理，也不复位新设备。另有用例验证同一轮另一个设备清理失败或另一 Hub 扫描出错时，已发生的断开仍能交付。

2026 年 12 月 16 日在集成基线 `493a7570f` 上补充以下故障注入。AArch64 QEMU 的内核测试共 267 项通过。

同日在 ROCK 4D 用包含 #11 的 `30515f524` 和 NPU 采样的临时镜像复核固定接线。相机与 Hub、ESP32-C3 同时在线，16 次状态回复均正确、两路轮速均为零。该次未做物理拔插。

- `stalled_first_port_cannot_hide_later_disconnects` 覆盖端口 1 反复寻址失败时，端口 4 仍可交付断开。先扫描各端口并交付移除，再串行复位、寻址，默认地址 0 同时只供一个端口使用。
- `failed_removal_keeps_ownership_without_resubmitting_disconnect` 注入 `InterfaceBroken`，核对故障设备保持隔离，逻辑断开仅上报一次，后续轮询不重试已失败的硬件移除。
- USBFS 的 `disconnect_wakes_all_waiters_and_stays_visible_to_late_pollers` 与 `same_address_new_generation_does_not_revive_old_fd` 分别验证旧节点消失、等待者全部唤醒和地址复用后旧句柄仍失效。

[内核断开回归](usbfs-tests.txt)在 AArch64 QEMU 中运行，267 项通过。只唤醒一个等待者时，第二个等待者的断言失败。忽略设备代次时，旧描述符的挂断断言失败。恢复实现后这两项都通过。虚拟机验证文件描述符语义，板上耗时另见[实测记录](reconnect/README.md)。

对比 #11 的根端口实现，第一处代码差异在连接变化位的处理。原下游 `HubDevice::changed_ports()` 清除 `C_CONNECTION` 后只看当前连接状态，快速拔插会保留旧 `Probed`。另一个问题是端口在寻址前就进入 `Probed`，寻址失败后不会重试。现在先交付旧设备移除事件，在下次扫描中复位新设备，待 `Core::connect_port()` 成功后才确认新拓扑。本次最早能观察到的路径差异见[枚举摘录](reconnect/usb.txt)和[逐轮记录](reconnect/README.md)。

`Core::detach_port()` 移除子树，跳过本轮扫描中已移除的 Hub，从子设备向父 Hub 释放未打开的设备。已打开的设备交由 USBFS 按旧设备标识断开，旧租约用代次隔离。USBFS 回收已删除节点的编号，在 2～127 内避开在线设备。失败的槽位或端点清理保留资源所有权，须同时核对内核告警。

旧设备断开时，USBFS 按代次收集打开文件的等待队列，释放锁后通知等待者。旧描述符的 `poll` 报告 `POLLERR | POLLHUP`，后续请求返回 `ENODEV`。同一编号分配给新设备后，旧描述符仍保持断开。此逻辑由根端口和下游设备共用，验证时需分别记录两条路径的应用退出时间和重连结果。

下游插拔不产生根端口中断。尚未接入 Hub 中断端点时，`hub_poll_task()` 每 250 ms 仅将存在外部 Hub 的空闲主控排队，无外部 Hub 时休眠。原有刷新任务仍独占探测，设备打开期间也能发布移除。该轮询间隔会影响下游重连时延，不能把两条路径的全部时间差归因于摄像头。

## 2. 构建程序

以下第 2、3 节保留早期配置和扩展排查方法。复现本次固定端口实测请直接参照[本次构建与操作](reconnect/README.md#复现步骤)。

在仓库根目录使用 Linux 和 AArch64 GNU 工具链。固定引用任务 6 的采集源码，复用其 libuvc、libusb 和 TurboJPEG 构建参数，避免两组摄像头测试条件不同。需在本地具备下列提交及 Cargo 源码缓存中的 `libusb1-sys 0.7.0` 和 `norm-uvc-src 0.3.0-nc`，也可用 `US`、`UV` 分别指定包目录。

### 2.1 摄像头与组合采集

任务 6 的 `build.sh` 固定编译同目录下的 `reopen.c`。第一个临时目录保留原程序，第二个目录仅替换编译入口，使用 [concurrent.c](concurrent.c) 和相同的 `frame.h` 解码 MJPEG。

```sh
set -eu
B="$PWD/benchmarks/starry/rock-4d-validation/dual-usb"
D=$(mktemp -d)
T=benchmarks/starry/rock-4d-validation/task6
rev=4f3720a6b13802b3c3963101670e9ba9471d1453
mkdir "$D/task6" "$D/live"
git archive --format=tar --output="$D/task6.tar" "$rev:$T"
tar -xf "$D/task6.tar" -C "$D/task6"
export JPEG_DIR="$PWD/benchmarks/starry/orangepi-5-plus-uvc-rknn/rknn-yolov8-image/3rdparty/jpeg_turbo"
OUT="$D/reopen" bash "$D/task6/build.sh"
cp "$D/task6/build.sh" "$D/task6/frame.h" "$D/live/"
cp "$B/concurrent.c" "$D/live/reopen.c"
OUT="$D/concurrent" bash "$D/live/build.sh"
```

### 2.2 静止查询

[esp_status.c](../../rock-4d-tennis-follow/esp_status.c) 只选择匹配的 CDC 数据端点。组合程序固定调用 `./esp_status --get-status`，发送 `0x21`，检查 `0x91` 应答、XOR、状态、两个轮速及距离控制标志。保持底盘静止，停止其他 CDC 使用者，禁用电机供电并单独保证控制板供电，避免拔插同时导致整车复位。

```sh
aarch64-linux-gnu-gcc -static -Os -s -Wall -Wextra -Werror \
    "$B/../../rock-4d-tennis-follow/esp_status.c" -o "$D/esp_status"
qemu-aarch64 "$D/esp_status" --selftest
sha256sum "$D/reopen" "$D/concurrent" "$D/esp_status"
```

当前 `concurrent` 在板端命名为 `tracked`。使用上述构建方法复核的两个静态程序摘要如下。

| 程序 | SHA-256 |
| --- | --- |
| `concurrent` | `2394cbf122595845a1e44e8c73f1b0b41749b43d7dbc66e18f12f510044b5fd8` |
| `esp_status` | `75aeee4597f3c95707d1124f23ef7f462d0994f6bb9f1444413057191446f7d3` |

## 3. 板端组合回归

同步集成分支并用 `cargo xtask starry build --preset rock-4d` 构建含两路主控的镜像。记录镜像与工具摘要、实际接线和完整内核日志。将三个程序传入板端新目录，把 `concurrent` 重命名为 `tracked`，赋予三个程序执行权限。各阶段执行 `cat /proc/bus/usb/devices` 与 `ls -l /dev/bus/usb/*` 保存描述符、端点和节点。当前 procfs 的 `Lev`、`Prnt`、`Port` 和速率使用固定值，物理路径需要用接线、主控总线、Hub 枚举和 xHCI 日志交叉确认。

### 3.1 同一摄像头的路径对照（扩展定位，本次未换口）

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

上层摄像头持续取流，下层连接 ESP32-C3。保持摄像头位置与接线不变。在板端程序目录下建立一个新目录，标准输出直接写入文件，保留终端输入和标准错误供交互使用。另行保存串口全程记录以核对内核消息。每次使用新的目录名，防止历史数据混入。

```sh
(
    set -e
    mkdir dual-01
    cd dual-01
    cp ../esp_status ./esp_status
    chmod +x ./esp_status
    cat /proc/bus/usb/devices >before.usb
    ls -l /dev/bus/usb/* >>before.usb
    code=0
    ../tracked --track-rejects >events.log || code=$?
    printf '%s\n' "$code" >exit.code
    cat /proc/bus/usb/devices >after.usb
    ls -l /dev/bus/usb/* >>after.usb
    cat exit.code
    exit "$code"
)
```

默认严格模式请去掉 `--track-rejects`，解码失败即退出。上面的命令复现记录拒帧的模式。只有收到指定格式、尺寸正确且非空的 MJPEG 数据，才会尝试解码。解码失败记录 `REJECT 序号 单调毫秒 数据字节数`，不计入有效帧，不延长有效帧超时。末行 `REJECTED` 记录拒绝总数。该模式用于判断拔插期间取流是否连续，判定时要同时报告解码失败数。

共三轮。每次出现 `ARM` 时先准备好相应的插头动作，按一次回车，再按下表操作。

| 串口提示 | 操作 |
| --- | --- |
| `DUAL UNPLUG` | 拔出下层 ESP32-C3 短线 |
| `DUAL REMOVED` | 保持拔出 |
| `DUAL INSERT` | 将短线插回原下层口 |
| `DUAL ENUM`、`DUAL QUERY`、`DUAL REPLY` | 保持插入，等待下一次提示 |

程序在同一 UVC 流中请求 MJPEG 640 × 480、30 fps，完整解码首批 12 帧后启动查询线程。每次拔出均核对 sysfs 设备和旧 usbfs 节点消失，断开状态至少保留一秒。插回后要求同总线、新地址、旧节点不存在，再用 `posix_spawn` 直接启动 `./esp_status --get-status` 查询静止状态。拔出和插入各留 20 秒操作窗口，包含人工延迟。等待 `ARM` 回车期间只暂停 150 秒总预算，取流和帧间隔检查始终运行。最后一次回复后再取 12 帧。

工作线程遇到错误会通知相机线程，主线程统一停止流、关闭句柄、释放设备引用、上下文与解码器，关闭日志并等待工作线程结束。发生 `DUAL_FAIL`、程序退出码非零、缺少 `DUAL_DONE` 或日志不完整时保留现场和失败记录。若库调用阻塞或程序被强制终止，仍需单独核查内核中的占用状态。

将 `events.log` 和 `frames.log` 一起取回主机，执行 `python3 -B "$B/audit.py" events.log frames.log`。每行 `DUAL` 记录动作、轮次、单调毫秒、摄像头、Hub、ESP 的总线与设备号。帧日志记录序号、解码完成毫秒和 RGB 总和。验收要求三次重新枚举、四次静止回复、断开窗口内仍有图像、帧序递增、相邻解码间隔不超过 1 秒并正常结束。该阈值用于识别停流，不保证无丢帧或实测达到 30 fps。
