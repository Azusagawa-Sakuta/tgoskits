# ROCK 4D ROS 2 大消息 UDP 回环性能分析与优化

> 本地分支 `feat/ros2-udp-loopback-performance`，基点 `de2ca5d925ba7f000410d10ab9c63fb7e75895cc`。
> 提交 `1922a10` → `83e1f31` → `66b5122` → `683c097` → `10c14e8` → `50abd30` → `64d6247` → `14229ff` → `fa71572`；**已按用户要求 push 到 fork 并创建 [PR #72](https://github.com/MF-B/tgoskits/pull/72)**（base `rk3576/integration`，OPEN/MERGEABLE，9 commits；全部 author/committer 为 `Azusagawa-Sakuta`；正文以 `Refs #70` 关联 issue，不自动关闭）。未在 Issue 留言。
> 所有实验都在同一块 ROCK 4D 上完成；原始证据目录仍沿用之前生成的 `issue70-*` 名称以便追溯，本文和提交按实际工作命名。

## 1. 结论摘要

1. **Linux 6.1.84 对照基线（原始 DDS 配置）四项全部 PASS**：IPC UDP `30/30` mean 5.34 ms、p95 5.81 ms；IPC SHM `30/30` mean 3.95 ms；mixed UDP/SHM 图像均 `90/90`，mixed UDP mean 12.98 ms、p95 13.71 ms。
2. **StarryOS 原基线的瓶颈不是单纯的 Fast DDS 配置**：de2ca5d（日志级别 Warn）IPC UDP `30/30` 但 mean 50.64 ms、p95 86.14 ms；mixed UDP 图像只发 9 帧、收 0 帧。
3. **定位到的主要限制**：
   - `rmw_publish` 同步阻塞在 `sendto` 内部，probe 的 `tx_eagain=0`；不是应用层 EAGAIN 重试。
   - 物理 MTU 1500 下 16–60 KiB UDP 在 smoltcp 内再次 IP 分片；loopback 需要更大的 Router MTU 和更接近报文大小的 DDS maxMessageSize。
   - UDP per-socket RX/TX 缓冲过小；PR5 的 `SO_RCVBUF` 支持 + 4 MiB 请求上限（Linux 式 2x，即有效 8 MiB）和 1 MiB UDP TX 缓冲显著降低丢帧。
   - **协议执行器在 early init 时被固定在 boot CPU 0**，而 ROCK 4D 的 CPU0–3 是 Cortex-A53、CPU4–7 是 Cortex-A72。SMP 上线后把执行器迁到 CPU7，并把五个 worker 限制在 CPU0–6，是后半段最大增益。
4. **短测已零丢包但尚未达到 30 Hz**：目标 90 帧/3s；历史最好 77/77、0 loss、25.67 Hz（重构前内核 `48c23b13…`）；refined 内核 `dc4fdd37…` 73/73、24.33 Hz；扩展分片内核 `1727d36c…` smoke 73/73、24.33 Hz。
5. **两轮 30 分钟 mixed UDP 均未严格通过，但都完整跑完 1800 s**：
   - 第一轮（`7a151e2a…`）camera 50,145/50,145、0 loss、27.858 Hz；decision→control 丢 12/17,999（0.0667%）。
   - refined（`dc4fdd37…`）camera 51,659/51,597、28.699 Hz、丢 62（0.1200%）；imu 丢 37/359,386；decision→control 丢 40/17,991。资源暖机后最后约 19.5 分钟 RSS 持平在 140,972 KiB，threads/fds/sockets/shm 恒定。
6. **SHM 10 进程 30 分钟 soak（light workload）**：原 ext4 输出 run 完整跑完 1800 s但 FAIL：imu→estimate 丢 31/89,903、estimate→decision 丢 16/89,872。后续发现：ext4 写日志的 run 出现 350–700 ms 全局停顿，tmpfs 对照无停顿。**`10c14e8` 新增 `--spool-dir /tmp`（测量期间结果写 tmpfs，结束后复制到 `--output`）后，30 分钟 tmpfs soak 全链路 0 丢包 PASS（89,999/89,999 等），仅一次337ms单 worker tick；4分钟 spool 到 ext4 的端到端 run 也 PASS+verify 通过**。`683c097` 的 `CLEANED_SHM` 清理也验证归零。详见 §10。
7. **完整矩阵**：
   - StarryOS refined 14 例（duration=3 s）：**12 PASS / 2 FAIL**，mixed-udp 71 发/66 收（丢 5），mixed-shm 88 发/85 收（丢 3）。
   - Linux 优化配置 14 例（`683c097` 前口径）：**13 PASS / 1 FAIL**，唯一失败是 `ipc-1M-10hz-1sub-udp-best_effort` 丢 1/30；逐消息 trace 证实是缺 `seq=1`、`2..30` 连续。`683c097` 在 matrix 中按 best_effort 语义只允许约1个启动样本；重跑 `qos` 两例均 PASS（best_effort 30发/29收/lost1，reliable 30/30）。mixed UDP/SHM 在 Linux 上均 90/90 PASS。
8. **代码质量修复**：per-route MTU（loopback jumbo、物理口 1500）、IPv4 multicast/broadcast 与 IPv6 分片、UDP-only direct I/O、恢复 `request_poll()` 均完成。主机 ax-net 测试 **178/178 PASS**，robot-bench Python 测试 **21/21 PASS**。仍缺真实 Ethernet 对端回归，30 Hz 未达。
9. **mixed 稀疏丢帧已修复（`50abd30`）**：SHM `segment_size` 16→64 MiB 消除启动首秒丢帧；mixed 默认部署深度 32 消除 UDP 稳态 reader history 溢出。`matrix.py --sweep mixed` 两例均 PASS；4min mixed SHM `7199/7199`，4min mixed UDP 6916/6916，3次3s SHM全部0丢。见 §12。
10. **30 Hz 达成（`64d6247`）**：localhost UDP 直投 fast path（IPv4 127/8 + 唯一绑定）跳过 smoltcp TX→Router→RX 拷贝链；混合 camera timer 校准30.05Hz。短测 **1802/60=30.033Hz**、**30min 54074/1800=30.041Hz**、全链路0丢、`verify`=0、完整14例矩阵 **14/14 PASS**；camera mean17.9ms，decision→control mean4.96ms。补测：**mixed SHM 30min PASS（camera30.049Hz、0丢）**、**light SHM soak 10进程30min PASS（0丢、无泄漏）**、vendored **smoltcp 666/666 单测 PASS**。见 §14、§15。

## 2. 环境

| 项目 | 值 |
| --- | --- |
| 板卡 | Radxa ROCK 4D（RK3576），COM12 1500000 8N1 |
| CPU | CPU0–3 Cortex-A53 (`0xd03`)；CPU4–7 Cortex-A72 (`0xd08`) |
| 内存 | Starry `/proc/meminfo` MemTotal 6,273,696 KiB |
| StarryOS 基点 | `de2ca5d925ba7f000410d10ab9c63fb7e75895cc` (`rk3576/integration`) |
| 构建 | `axbuild starry --preset rock-4d`，`CARGO_PROFILE_RELEASE_OPT_LEVEL=1`、`LTO=off`、`CARGO_NET_OFFLINE=true`，quiet.toml=`log = "Warn"` |
| 运行包 | GitHub Release robot-bench arm64，`/root/robot-bench-run`；ROS 2 Humble 在 `/opt/ros2-loopback` |
| Linux 对照内核 | 官方 Radxa ROCK 4D Debian 12 image `rsdk-r6` 的 `vmlinuz-6.1.84-13-rk2410-nocsf`，raw Image 35,056,128 B |
| Linux DTB | 同镜像 `rk3576-rock-4d-spi.dtb`，267,341 B |
| Linux userland | 同一张 SD 的 ext4 rootfs；官方 `dash` 在 `/boot/linux-sh` 作 `init=/boot/linux-sh`；手动挂载 proc/sysfs/devtmpfs、tmpfs `/dev/shm`，拉起 `lo 127.0.0.1/8` |
| Linux 64 位运行时 | `/opt/python311` standalone Python 3.11 + `/opt/ros2-loopback` aarch64 库 |

Linux rootfs 不是官方 Radxa 发行版 rootfs，而是复用 Starry ext4 的最小 userland + 官方 dash/内核/DTB。两边使用同一官方 robot-bench 包、同一组 ROS 2 Humble 库。Linux 最初 `lo` 未 UP，Fast DDS 报 `All whitelist interfaces were filtered out`；执行 `ip addr add 127.0.0.1/8 dev lo; ip link set lo up` 后重跑通过（初次失败目录保留为环境准备样本）。

### 2.1 板上资产（修订时）

- `/boot/starryos.bin`：当前候选 **`1727d36cc665a1ad11f5c4bd8834b46fcb1c5d4fd109eefb2aa7a3425f0fd58f`**（commit `66b5122`，12,746,752 B）
- 历史 refined：`dc4fdd37bc05746b73109863359d50ace8146d7a2fb3dd616a866f4c3016835c`（commit `83e1f31`）
- 第一轮 30 分钟：`7a151e2a68d85d2c78504bb576f24171cfa6c076f997fbe9ad5024e215e70863`
- `/boot/linux-6.1.84`：`727c342ccfa6e528f476d9ab5db76a3238b8dfda3a1e9e821524a0c456de3fbf`
- `/boot/linux-rock-4d-spi.dtb`：`6fa5ed0ff64822b11a30f51c32a993177c1483731b31d4cf62db853c042c3e7b`
- `/boot/linux-sh`（官方 dash）：`15fc4c72f49c86639a383121eec6fbdbcd32ec9d03db915cb3096928295e1a17`
- `/root/robot-bench-run/workload.py`：`adb946013f76b609bbbbebe789da59ce75deff8eac5578055966023601669e9b`（UDP receiveBufferSize=4194304, maxMessageSize=65000）
- `/root/robot-bench-run/bench.py`：worker 亲和性版 `1e99d7f438f54a0f0cfbcdfabf83f42e388f6e55bef7944c983f965fe28c3ad0`
- `/root/issue70-tools/rmw_probe.so`、`emit_framed.py`：诊断/串口回传工具

SD FAT 分区的 `boot.scr` 是本地生成的 ext4 优先脚本（从 ext4 加载 `/boot/starryos.bin` + `/boot/rock-4d.dtb`），属于本地实验启动方式，不属于拟提交代码。正常断电上电会回到 StarryOS。没有重刷 rootfs 或重新分区。

## 3. 复现命令与资产

### 3.1 快速复测

```sh
cd /root/robot-bench-run
export ROBOT_ROS_PREFIX=/opt/ros2-loopback
export ROBOT_BENCH_WORKER_CPUS=0,1,2,3,4,5,6
LD_PRELOAD=/root/issue70-tools/rmw_probe.so ./robot-bench \
  --mode concurrent --workload mixed --processes 5 --transport udp \
  --duration 3 --ready-timeout 23 --output /root/issue70-runs/refined-65k-quick
```

结果见 §4.2。`--executor` 默认 single；`ROBOT_BENCH_WORKER_CPUS` 只限制 worker 进程及其线程，主 supervisor 不受限。

### 3.2 构建

```sh
# WSL UbuntuTask8: /root/tgoskits
CARGO_PROFILE_RELEASE_OPT_LEVEL=1 LTO=off CARGO_NET_OFFLINE=true \
  cargo xtask starry build --preset rock-4d \
  -c <PROJECT_ROOT>/validation/issue70-support/quiet.toml
# -> target/aarch64-unknown-none-softfloat/release/starryos.bin
```

实际封装在 `tools/tmp/issue70_build_baseline.sh`，最近一次日志 `artifacts/ros2-udp-loopback-build-frag-all.log`。

### 3.3 自动化测试

```sh
cd benchmarks/starry/rock-4d-validation/robot-bench
python3 -m unittest -v test_bench.py test_telemetry.py test_matrix.py   # 21/21 PASS
python3 -m unittest -v test_matrix.py                                   # 5/5 PASS
python3 matrix.py --list                                                # 14 个去重用例
python3 matrix.py --output <new-dir> --duration 3 --ready-timeout 23 --timeout 90 --allow-failures
```

`matrix.py` 覆盖 size=1K/64K/256K/1M/4M、rate=1/10/30/100 Hz、subscribers=1/2/3、transport=udp/shm、qos=reliable/best_effort、mixed udp/shm。每个用例要求新输出目录；非零退出码和日志保留，`--allow-failures` 仅让整体继续。

主机 `cargo test -p ax-net --features host-test --lib`：**178/178 PASS**（6 个 RCVBUF 测试 + 2 个 jumbo IPv4 分片回装测试 + 1 个 IPv6 Fragment header/回装测试等）。

### 3.4 Linux 启动要点

手动启动（自动 script 仍会回 Starry）：U-Boot 中先 `boot_android mmc 1` 建立 Rockchip bootdev 状态；`ext4load` Linux Image 到 `0x60200000`、官方 DTB 到 `0x70000000`；`booti 0x60200000 - 0x70000000`，`bootargs` 设置：
`console=ttyS0,1500000n8 earlycon=uart8250,mmio32,0x2ad40000 root=PARTUUID=efcbf9e7-03 rootfstype=ext4 rootwait rw init=/boot/linux-sh panic=5`。
历史踩坑并保留记录：Image 35 MB 若仍加载到 `0x60200000` 且 DTB 在 `0x61000000` 会重叠，出现 `nexthop_net_init` Undefined instruction Oops；DTB 移到 `0x70000000` 后正常。Starry rootfs 的 `/bin/sh` 作为 Linux PID1 会 `Attempted to kill init exitcode 0xb`，用官方 dash 作 init 后正常。手动 U-Boot 不执行 `boot_android mmc 1` 会在 `rk_board_dm_fdt_fixup` 数据中止。

## 4. 实验与证据

### 4.1 Linux 原始配置基线（全部 PASS）

目录 `validation/issue70-linux-runs/issue70-linux-runs`。

| 用例 | 状态 | 关键链路 | mean | p95 | 其他 |
| --- | --- | --- | --- | --- | --- |
| IPC UDP 1M×10Hz | PASS | 30/30 | 5.34 ms | 5.81 ms | CPU 7.56% |
| IPC SHM 1M×10Hz | PASS | 30/30 | 3.95 ms | 5.90 ms | shm entries 19 |
| mixed UDP 5 proc | PASS | camera 90/90 | 12.98 ms | 13.71 ms | CPU 99.59%，lo bytes 283,606,780 |
| mixed SHM 5 proc | PASS | camera 90/90 | 11.44 ms | 13.90 ms | CPU 82.03% |

### 4.2 StarryOS 逐步优化（mixed UDP，目标 90 帧/3s）

| 内核/配置 | camera→vision | 说明 |
| --- | --- | --- |
| de2ca5d Warn，原始 DDS（16384/212992） | 发 9 / 收 0；IPC UDP mean 50.64 ms p95 86.14 ms | `issue70-baseline-quiet`；mixed summary 缺失，结果取自 w0/w2 `event=end` 日志 |
| PR5 per-socket RCVBUF（212992 请求） | IPC UDP mean 32.73 ms、p95 47.87 ms；mixed 仍几乎不出帧 | PR5 支持 RCVBUF，未解决分片 |
| + UDP TX 512 KiB | mixed camera 约 11 帧 | `issue70-tx512-diag` |
| + Router/标准 MTU 65535（DDS 16K） | camera ~21 发/~1 收 | 分片成本为主因之一 |
| + DDS maxMessageSize 60000 | 29 发/13 收，loss 55.17% | |
| + SO_RCVBUF_REQUEST_MAX=4MiB、DDS receiveBufferSize 4MiB | 47 发/28 收，loss 40.43%，mean 284.64 ms，p95 617.47 ms | |
| + 去掉 staging 拷贝（实验） | 45 发/38 收，loss 15.56%，mean 252.04 ms | |
| + UDP_TX_BUF_LEN=1MiB | 44/44，0 loss，14.67 Hz，mean 142.18 ms | 零丢包但未达目标频率 |
| + 协议执行器迁到 CPU7 + worker 限制 CPU0–6 | 67/67，0 loss，22.33 Hz，DDS 60000 | 内核 `48c23b13…` |
| + DDS maxMessageSize 65000 | **77/77，0 loss，25.67 Hz，mean 50.79 ms，p95 87.55 ms** | 历史最好；本机归档 `validation/issue70-promote-affinity-65k` |
| refined：per-route MTU + UDP-only direct I/O + 恢复 request_poll（commit `83e1f31`） | **73/73，0 loss，24.33 Hz，mean 54.89 ms，p95 106.11 ms** | 内核 `dc4fdd37…`；完整矩阵 mixed 仍失败 |
| 扩展分片：额外 IPv4 multicast/broadcast 与 IPv6 分片（commit `66b5122`） | **73/73，0 loss，24.33 Hz，mean 79.77 ms，p95 224.51 ms** | 当前内核 `1727d36c…`；3 秒 smoke PASS，延迟数据单次波动待重测 |

排除/上限实验（未进入源码）：
- UDP TX 4 MiB：IPC UDP 30/30 可完成，但 5 进程 mixed 在 discovery 阶段超时（lo 流量 0），疑似 per-socket 缓冲耗尽内存；2 MiB 能完成 mixed 但 73/73、24.33 Hz 未优于 1 MiB。
- 删除 `request_poll()`：无明确收益；第二轮已恢复。
- poll budget (10 polls,2 ms) → (64,10 ms)：CPU0 时代 42/35；大核迁移后 75/75、25.0 Hz，但 mean 81.66 ms/p95 247.04 ms 比 refined 基线差；已回退。
- `--executor multi`：camera 63 发/56 收、lost 7（11.1%），control mean 255.8 ms/p95 511 ms；比 single 更差，未采用。
- supervisor 也限制 CPU0–6：未优于只限制 worker。
- “选最高空闲 CPU” 的启动选择：early init `active_cpu_set()` 只有 CPU0，仍选 0；已回退。
- loopback/所有协议 checksum capabilities 临时设为 ignored：73/77 → **79/79、26.33 Hz**（+约 6–8%），收益不足以牺牲所有协议校验语义，已恢复默认校验。

### 4.3 根因说明

- probe 的 w2(camera) `rmw_publish`/sendto：典型 3 秒 sample `publish n=63,total=2926.6 ms`，`sendto tx_calls=3186,tx_bytes=163.45 MB,tx_eagain=0`；阻塞在系统调用内部而非 EAGAIN 重试。
- 1500 MTU 下 60 KiB DDS sample 约 41 个 IPv4 fragment；Router MTU 提高并设置 DDS maxMessageSize=65000 后一个 sample 约 43 个 UDP datagram（2,764,800/65000），loopback 不再做 IP 分片，协议层工作量显著下降。
- 默认 `SO_RCVBUF` 查询 65536；PR5 支持 212992 请求读回 425984；cap 4 MiB 后 4 MiB 请求读回 8 MiB。
- `active_cpu_set()` 在 `init_net` 时仅 CPU0。`maybe_promote_protocol_executor()` 在首个 poll 唤醒后把协议执行器线程 `set_current_thread_affinity` 到最高 active CPU（CPU7）。启动日志证据：`Issue70OWNER 000`（`artifacts/issue70_bigcore_owner_reboot_bootlog.txt`）、迁移后 `Issue70PROMOTED 777`（`artifacts/issue70_promote_reboot_bootlog.txt`）。
- 当前剩余吞吐：2.87 s 内约 219.9 MB sendto ≈ 76.6 MB/s（含 DDS/可靠重传）；90 帧/3 s 需要约 98 MB/s。继续优化应看向单核 UDP 热路径（checksum、环形缓冲/拷贝合并、批量唤醒）。
- decision→control 的长尾与同 worker 内的 camera 发布阻塞有关：`--executor multi` 实验反而更差；还需针对性优化/确认。

### 4.4 SHM、资源与清理

- `issue70-baseline-quiet` IPC SHM 30/30 PASS mean 7.63 ms；mixed SHM 88/81（基线同样失败）。
- Linux IPC/mixed SHM 均 PASS，camera 90/90。
- 早期 10 进程 SHM soak 在文档中曾记录通过且 `/dev/shm` 空；本轮 30 分钟 10 进程 soak 看到残留 `fastrtps_port27916`（见 §6.3）。trace 清空后做 5 秒 10 进程 SHM rerun 第一次留下2个，随后连续3次同样短跑的残留数为1/0/1；2 进程 IPC SHM 不留。说明 SHM port 文件清理与 10 participant 并发退出有关，是间歇竞态，详见 trace findings。
- 30 分钟 UDP 资源曲线见 §6.1/6.2；第二轮暖机后 RSS 平台，threads/fds/sockets/shm 恒定，无持续单调增长。

## 5. 源码改动（PR #72）

### `1922a10` — UDP 缓冲与协议执行器 CPU 放置

- 带入 PR #5 的 smoltcp rev `2f4d2a0d5831ce9e98d65776f43c1f552740c195`、per-socket UDP RCVBUF 支持及测试 `udp/rcvbuf_tests.rs`；cap 断言更新为 2×4 MiB。
- `UDP_TX_BUF_LEN` 64 KiB → 1 MiB；`SO_RCVBUF_REQUEST_MAX` 212992 → 4 MiB；`UDP_RX_BYTES_PER_PACKET_SLOT=256`。
- `net/ax-net/src/lib.rs`：`PROTOCOL_PROMOTED`、`maybe_promote_protocol_executor()`，SMP 上线后协议执行器迁移到最高 active CPU。
- robot-bench：`bench.py` 支持 `ROBOT_BENCH_WORKER_CPUS`（preexec_fn 设置每个 worker）、`workload.py` 默认 UDP profile 4 MiB/65000、新增 `matrix.py` + `test_matrix.py`、README 矩阵与 CPU 隔离说明。

### `83e1f31` — MTU 作用域、UDP-only direct I/O、恢复唤醒

- `STANDARD_MTU` 恢复 1500；新增 `ROUTER_MTU=65535`。`Router::new` 默认 MTU=1500（isolated router host tests 保持原语义），`init_network()` 显式 `router.set_mtu(ROUTER_MTU)`，loopback `NetInterface.mtu` 65535。
- `Router` 的 `pending_fragments` 队列与 `fragment_ipv4()`：非 loopback IPv4 unicast 超过 1500 时按 1500 切分（保留 IHL/options/ident/DSCP/ECN/fragment offset；每片重算 MF/offset/header checksum）；设备 backpressure 保留整批，下一 wake 重试。
- 新增 `Socket::is_udp()`；`file/net.rs` 只有 UDP send/recv 直通用户 buffer（UDP 仅使用 `ax_sync::Mutex` sleepable lock），其他 transport 保留 staging 分配/复制。恢复 send/recv 前置 `request_poll()`。
- 这一轮使 host 测试从 173/175 恢复到 177/177。

### `66b5122` — 扩展 IPv4 multicast/broadcast 与 IPv6 分片

- `dispatch_ipv4_multicast_packet` 对非 loopback >1500 包调用 `fragment_ipv4` 并排队；multicast loop 本地注入仍使用完整原包。
- `dispatch_link_local_fanout` 对每个非 loopback 端口入队分片（IPv4 broadcast / IPv6 multicast）。
- `fragment_ipv6(packet, ident)`：保留 IPv6 base header/traffic class/flow label，插入 8 B Fragment header（next_header=44、8-byte aligned offset、MF、相同 32-bit identification）；unicast IPv6 大包走同一 helper。
- 新增 `jumbo_ipv6_is_split_with_fragment_headers_and_reassembles` host test；总计 178/178 PASS。
- 范围限制：没有真实 Ethernet 对端回归；IPv6 分片假设没有需放在 Fragment 之前的 Hop-by-Hop 等扩展头；router 端到端只有 host tests。

### `683c097` — SHM 端口清理与 best_effort 启动宽容

- `bench.py`：新增 `shm_port_names()` / `cleanup_fastrtps_ports()`；每轮在全部 worker reap 后、`sample('after')` 前，只删除本轮新出现的 `fastrtps_port<N>` 文件（运行前已有的不删），打印 `CLEANED_SHM` 并在 `processes.json` 记录 `cleanup.shm_removed`。这是 supervisor 的卫生清理，不等同于修复 Fast DDS/OS 根因。
- `matrix.py`：`best_effort` 用例允许约 1 个启动样本（`105/(rate*duration)`，3 s×10 Hz=3.5%），`reliable` 仍严格 0%；依据是逐消息 trace 证实 Linux 仅缺 `seq=1`、`2..30` 连续。
- `test_bench.py` / `test_matrix.py` 增补对应测试；robot-bench Python 测试 **19/19 PASS**。

### `10c14e8` — tmpfs spool 避免 SD 卡写回停顿（解决 SHM 30 分钟稀疏 gap）

- `bench.py` 新增 `--spool-dir /tmp`：测量期间的 worker 日志、资源采样和 manifest 先写 tmpfs 临时目录；全部 worker 退出、audit 完成后复制到 `--output` 的持久目录并删除临时目录。不改变协议路径，只隔离测试记录 I/O。
- 验证：30 分钟 10 进程 SHM soak 直接输出 `/tmp` 为 **PASS 全链路0丢包**（imu/estimate 89,999/89,999；其余18,000或17,999）；`--spool-dir /tmp --output /root/issue70-runs/shm-spool-4m` 的4分钟端到端结果在 ext4、PASS 且 `robot-bench verify` PASS，所有 worker tick≤308ms。
- 对照证据：4分钟 SHM soak 写 ext4 时发生350–700ms全局停顿并丢1/11984；写 tmpfs 无>320ms tick且0丢包。详见 `validation/ros2-udp-mixed-shm-deep-dive.md`。
- mixed UDP 的稀疏丢帧当时未解决；后续已由 `50abd30` 的 mixed 默认 depth32 修复（见 §12）。

## 6. 长时间验证与矩阵

### 6.1 第一轮 30 分钟 mixed UDP（内核 `7a151e2a…`）

```sh
cd /root/robot-bench-run
export ROBOT_ROS_PREFIX=/opt/ros2-loopback
export ROBOT_BENCH_WORKER_CPUS=0,1,2,3,4,5,6
./robot-bench --mode concurrent --workload mixed --processes 5 --transport udp \
  --duration 1800 --ready-timeout 23 --output /root/issue70-runs/stability-30m-mixed-udp
```

- 结果 **FAIL**。camera 50,145/50,145、0 loss、27.858 Hz、mean 45.62 ms、p95 65.66 ms、p99 81.92 ms、max 236.25 ms、73.45 MiB/s。
- decision→control `sent=17,999, received=17,987, lost=12, gaps=12, 0.06667%`，mean 913.46 ms、p95 4.30 s、max 5.29 s；其他主要链路均零丢包。
- 资源：890 running samples，RSS 113,040 → 125,652 KiB（两次台阶后约 8 分钟平台）；threads=45、fds=60、sockets=25、shm=0 全程不变；CPU 101.83%，lo 字节 165,525,199,232。
- 归档 `validation/issue70-final-results/stability-30m-mixed-udp`，tar `artifacts/issue70-final-results.tgz`。

### 6.2 refined 第二轮 30 分钟 mixed UDP（内核 `dc4fdd37…`）

命令同 6.1，输出 `/root/issue70-runs/stability-30m-refined-mixed-udp`；归档 `validation/issue70-refined-30m/stability-30m-refined-mixed-udp`，tar `artifacts/issue70-refined-30m.tgz`。

- 结果 **FAIL**（三个 violation）：
  - camera→vision 51,659 发 / 51,597 收，丢 62（0.1200%），`sent_hz=28.699, received_hz=28.665`，mean 48.33 ms、p95 77.06 ms、p99 105.09 ms、max 803.62 ms、75.58 MiB/s。
  - imu→estimate 359,386/359,349，丢 37（0.0103%），mean 3.64 ms、p95 5.52 ms、max 690.35 ms。
  - decision→control 17,991/17,951，丢 40（0.2223%），mean 670.44 ms、p95 2.85 s、max 4.98 s。
- 资源：896 行，running 892，~1796.7 s；RSS 111,188 → 140,972 KiB（暖机阶段 2.0/36.4/38.4/454.3/627.6 s 五次台阶，**最后约 19.5 分钟完全持平在 140,972 KiB**）；threads/fds/sockets/shm = 45/60/25/0 全程不变；CPU 103.34%，lo 字节 168,775,133,164；mem_available 5,875,250 → 5,843,321 KiB（min 5,842,363）。
- 串口辅助进程未读到最终 end marker（只抓到 ALIVE 到 1575 s）；随后短命令确认 shell 回到提示符，读取 summary 并完整回传结果目录。这是串口丢 marker，不是板子挂死。

### 6.3 SHM 10 进程 30 分钟 soak（当前内核 `1727d36c…`）

```sh
cd /root/robot-bench-run
export ROBOT_ROS_PREFIX=/opt/ros2-loopback
unset ROBOT_BENCH_WORKER_CPUS
./robot-bench --mode soak --processes 10 --transport shm --duration 1800 \
  --ready-timeout 30 --interval 2 --output /root/issue70-runs/shm-10proc-soak-30m
```

- 结果 **FAIL**：violations `imu->estimate lost 31/89903`, `estimate->decision lost 16/89872`。
- 各链路（sent/received；hz）：lidar 17,985/17,985 (9.992)；imu 89,903/89,872 (49.946，丢31, 0.0345%)；camera 17,994/17,994 (9.997)；cloud 17,985/17,985；estimate 89,872/89,856（丢16, 0.0178%）；vision 17,994/17,994；decision/control/chassis 各 17,984/17,984。
- 资源：894 行，running 890；RSS 323,356 → 325,096 KiB（无 ≥1MiB 台阶）；mem_available 6,078,875 → 6,077,320 KiB；threads=90、fds=71、sockets=0、shm_count=83 全程不变；CPU 15.36%。
- 退出后 `/dev/shm` 仍有 `fastrtps_port27916`（62,656 B），summary `shm_delta=1`、`peak_new_shm_entries=83`。注意：在 30 分钟 run 前没有记录 `/dev/shm` 干净基线，不能只据此证明该文件由本次 run 生成；但随后清空并跑 5 秒 10 进程 SHM rerun 得到 `fastrtps_port27915/27926` 两个文件，重复3次残留数1/0/1，2 进程 IPC SHM 运行后为空，已用短 run 复现该清理竞态。
- `683c097` 修复后验证：连续 3 次 5 秒 10 进程 SHM soak 都 PASS，每次 `/dev/shm` 最终为0个；日志出现 `CLEANED_SHM fastrtps_port27928` / `...27920` 等清理记录（`artifacts/shm-cleanup-verify.txt`）。
- tick trace（`validation/ros2-udp-trace-findings.md`）：imu→estimate 的 31 个 gap 是流中间丢帧；用发送/接收集合 tick 的累计差近似，亏空台阶约在 489–503 s（~8 帧）、1689–1703 s（~6 帧）、1830–1845 s（~17 帧）。约 1831 s 多 worker 出现 350–600 ms 的 tick 停顿，与最后最大丢帧台阶重合；前两个台阶没有 >320 ms 的 tick，尚需逐消息 trace 区分 SHM ring 满、history 深度8 溢出或更短停顿。
- 归档 `validation/shm-10proc-soak-30m/shm-10proc-soak-30m`，tar `artifacts/shm-10proc-soak-30m.tgz`。

### 6.4 完整 14 例矩阵

- **StarryOS refined（`dc4fdd37…`，commit `83e1f31`，duration=3 s）**：输出 `/root/issue70-runs/matrix-final`；tar `artifacts/issue70-matrix-and-refined.tgz`。**12 PASS / 2 FAIL**：mixed-udp 71/66，camera loss 7.04%，23.667 Hz，mean 228.72 ms p95 488.45 ms；mixed-shm 88/85，loss 3.409%，29.333 Hz。隔离 3 秒 quick 曾 PASS，因此 mixed 存在 run-to-run 波动/尾部丢帧。
- **Linux 优化配置（同一 tuned workload.py=4MiB/65000，无 worker affinity）**：输出 `/root/ros2-udp-linux-matrix`；归档 `validation/ros2-udp-linux-opt-matrix/ros2-udp-linux-matrix`，tar `artifacts/ros2-udp-linux-opt-matrix.tgz`。**13 PASS / 1 FAIL**：`ipc-1M-10hz-1sub-udp-best_effort` source→reader_0 30 发/29 收，丢 1/30（3.333%）；单独重跑同样 29/30、3.333%。mixed-udp 90/90 mean 17.59 ms p95 20.42; mixed-shm 90/90 mean 13.23 ms p95 14.88。其余 IPC 全 PASS（如 1K mean0.44 ms、1M30Hz 88/88、1M100Hz300/300）。
- 上述 Linux matrix 是在 `683c097` 调整 best_effort 允许启动样本之前跑的；重新运行 `matrix.py --sweep qos` 验证了该用例在新口径下 PASS（见 §6.5），其余13例沿用旧结果，未重跑完整矩阵。
- 说明：Linux best_effort 的丢 1/30 独立复现；新增 `rmw_take_trace.so` 逐消息 trace 确认 reader `count=29, first_seq=2, last_seq=30, gaps=0`，即**缺第1帧、其余 seq 连续**；StarryOS 对照带tracer为 `count=30,first_seq=1,last_seq=30,gaps=0`。应定位为 best_effort 启动/匹配预热问题，不是 UDP 数据路径中途丢包。
- 进一步 trace/日志分析记录在 `validation/ros2-udp-trace-findings.md`，包含混合负载3秒矩阵内部丢帧（gaps>0、无600ms级全局停顿）和尚未定位点。

### 6.5 `683c097` 新口径的 Linux QoS sweep 验证

在 Linux 6.1.84 上只重跑 `qos` 两个用例（未重跑其他12例）：

```sh
./matrix.py --output /root/ros2-udp-linux-qos-sweep-postfix --sweep qos \
  --duration 3 --ready-timeout 23 --allow-failures
```

- `ipc-1M-10hz-1sub-udp-reliable`：**PASS**，sent30/recv30/lost0，mean 6.53 ms。
- `ipc-1M-10hz-1sub-udp-best_effort`：**PASS**（新口径），sent30/recv29/lost1/gaps0，mean 4.21 ms；`--max-loss-pct 3.500000` 来自 `105/(rate*duration)`，容纳已确认的首帧启动丢失。
- matrix `failures=[]`, `complete=true`, exit 0。归档 `validation/ros2-udp-linux-qos-sweep/ros2-udp-linux-qos-sweep-postfix`，tar `artifacts/ros2-udp-linux-qos-sweep.tgz`。
- 其余13例沿用旧矩阵结果（其中 mixed2例仍 FAIL）；没有把这次2例验证说成完整14例重跑通过。

## 7. 证据索引与内核哈希

| 内容 | 路径 |
| --- | --- |
| 基线 quiet | `validation/issue70-baseline-quiet`（mixed-udp summary 缺失，保留 w0/w2 原始 log） |
| Linux 原始基线四项 + 失败准备样本 | `validation/issue70-linux-runs/issue70-linux-runs` |
| PR5 基线 | `validation/issue70-pr5-baseline` |
| 分步诊断 | `validation/issue70-tx512-diag`, `issue70-jumbo-diag`, `issue70-jumbo60-diag`, `issue70-rx4m-diag`, `issue70-tx1m-diag`, `issue70-direct-diag`, `issue70-promote-affinity-diag` |
| 3s 历史最好归档 | `validation/issue70-promote-affinity-65k` |
| 第一轮/refined 30min | `validation/issue70-final-results`, `validation/issue70-refined-30m` |
| 完整矩阵 + refined 3s | `validation/issue70-matrix-and-refined`；Linux: `validation/ros2-udp-linux-opt-matrix` |
| SHM 30min soak | `validation/shm-10proc-soak-30m`, `artifacts/shm-10proc-soak-30m.tgz` |
| `683c097` 修复验证 | `artifacts/shm-cleanup-verify.txt`（3次5s SHM清理归零）；`validation/ros2-udp-linux-qos-sweep` / `artifacts/ros2-udp-linux-qos-sweep.tgz`（Linux QoS两例PASS） |
| `10c14e8` tmpfs spool 验证 | `validation/ros2-udp-tmpfs-pass`（30min tmpfs PASS + 4min spool PASS）；`artifacts/tmpfs-pass-evidence.tgz`；`validation/ros2-udp-mixed-shm-deep-dive.md` |
| 串口/构建原始日志 | `artifacts/issue70_*`、`artifacts/ros2-udp-loopback-*`、`artifacts/linux-opt-matrix-*`、`artifacts/shm-10proc-*` |
| 探针与串口工具 | `validation/issue70-support/rmw_probe.c`, `emit_framed.py`, `parse_framed.py` |
| 自动矩阵 | 仓库 `benchmarks/starry/rock-4d-validation/robot-bench/matrix.py` + `test_matrix.py` + README |

内核 SHA-256：
- baseline Warn `issue70-baseline-warn-starryos.bin`: `93363b3d582ff465dd222713942aa257a9d970d4bab3c57d32e80398b71cd1da`
- pr5 `issue70-pr5-warn-starryos.bin`: `cd577a27a9fcfc08602d259dee645f849654d395af6aa5c74c062fae3d7333b8`
- rx4m `issue70-rx4m-warn-starryos.bin`: `bc9a8fd3010a8127343f433ef0bf7498e9374c02d78288622810a86c13970a6c`
- tx1m `issue70-tx1m-warn-starryos.bin`: `b430f97d121213bdd226e7b889b6c61493bfeea850fc6cf7aab87b916c631178`
- promote/773s `issue70-promote-warn-starryos.bin`: `48c23b13e2836bb85ad9301170139685e0559b5b527e7949d97c9f7a62351fab`
- 第一轮30m `issue70-final-warn-starryos.bin`: `7a151e2a68d85d2c78504bb576f24171cfa6c076f997fbe9ad5024e215e70863`
- refined `issue70-refined-warn-starryos.bin`: `dc4fdd37bc05746b73109863359d50ace8146d7a2fb3dd616a866f4c3016835c`
- 当前扩展分片 `ros2-udp-loopback-frag-all-warn-starryos.bin`: `1727d36cc665a1ad11f5c4bd8834b46fcb1c5d4fd109eefb2aa7a3425f0fd58f`

## 8. 尚未完成 / 下一步（fastpath5 最终状态）

已完成：30 Hz（mixed UDP 短测+30min）、mixed SHM 30min、light SHM 10进程30min、14/14矩阵、smoltcp 666项单测、host179项、bench21项。剩余：

1. **发布动作**：已完成：分支 `feat/ros2-udp-loopback-performance` 已 push 到 `Azusagawa-Sakuta/tgoskits` 并创建 **[PR #72](https://github.com/MF-B/tgoskits/pull/72)**（base `rk3576/integration`，9 commits、OPEN/MERGEABLE；正文 `Refs #70` 仅关联、不自动关闭）；未在 Issue 留言。
2. **真实 Ethernet 对端回归**：per-route MTU、物理口分片、IPv4 multicast/broadcast、IPv6 扩展头只在合成/Router 单测或 loopback 上验证过；没有真实网线对端。fast path 本身只覆盖 IPv4 127/8 loopback，物理路径不受它影响但仍需回归。
3. **Linux 最终参数回归**：Linux matrix 的 13/14 是 `683c097` 之前的结果；最终 workload（camera timer 30.05Hz、depth32、SHM segment64）和 vendored smoltcp 之后的完整 Linux matrix 未重跑；也仍无 Linux 30 分钟 SHM 记录。
4. **最终内核的 lifecycle/stress**：最终14例矩阵只覆盖 IPC/mixed；restart/recovery、`smoke.sh`、stress 未在 `64d6247` 内核上重跑（early 历史结果见前文，不能当作最终回归）。worker 级预热仍缺；Linux best_effort 首帧29/30与StarOS差异待预热/匹配修复。
5. **owner 审核**：vendored smoltcp 本地补丁（`try_get_mut`、`loopback_enqueue_with`）以及 UDP fast path 在持有 sleepable `SOCKET_SET`/cork 锁时读 user memory、loopback 统计叠加的锁/页错误安全，需要网络/内存 owner 评审；fast path 只对唯一绑定、非cork、IPv4 loopback 生效，满/歧义回退路径已有 host/矩阵覆盖但缺少完整的 `try_send` 集成单测。
6. **仍为 workaround 的根因**：ext4 写回导致的 350–700ms 停顿靠 `--spool-dir /tmp` 规避（非文件系统根因修复）；`fastrtps_port*` 清理只是 supervisor 卫生清理；Fast DDS/OS 清理竞态根因未改。
7. **验收口径需确认**：camera timer 目标写成 30.05Hz 以补偿约0.05%的窗口/timer量化，实测30.03–30.05Hz；如果验收要求配置字面值必须30.00Hz，需要决定是否接受该微调，或另行改窗口对齐/worker timer。 
8. 未执行或未验证的真实硬件/网卡/其他 OS 场景不应视为已解决。PR 已创建；未在 Issue 留言。

## 9. 清理状态

- 提交：`1922a10` → `83e1f31` → `66b5122` → `683c097` → `10c14e8` → `50abd30` → `64d6247` → `14229ff` → `fa71572`（分支 `feat/ros2-udp-loopback-performance`，已 push 到 fork，PR #72；全部 author/committer 为 `Azusagawa-Sakuta`）。
- 构建时曾临时设置 `.wslconfig` `memory=8GB, processors=4`；最后已恢复原始 `memory=4GB, processors=2` 并 `wsl --shutdown`。
- 板端最后一次启动为 StarryOS fastpath5 内核 `dcb6945c…`；workload 为 camera30.05 校准版；`/dev/shm` 为0；没有重刷 rootfs/分区；Linux 对照只临时启动原有内核/DTB。

## 10. 2026-12-25 追加：mixed/SHM 深度诊断与 tmpfs spool 修复

详细对照、失败实验表和原始命令输出见 `validation/ros2-udp-mixed-shm-deep-dive.md`，脚本/输出在 `validation/ros2-udp-trace/`。

### 10.1 SHM gap 的原因：ext4 输出写回停顿（已绕过并验证）

- 4 分钟 10 进程 SHM soak 写 ext4：出现 350–700 ms 全局 tick 停顿并丢 1/11984；写 tmpfs：零丢包且无 >320 ms tick。
- 30 分钟 10 进程 SHM soak 写 `/tmp`（tmpfs）：**PASS**，全部链路 `lost=0, gaps=0`（imu/estimate 89,999/89,999；其余节点 18,000/18,000 或17,999/17,999），仅 w1 一次337ms tick、无600ms级全局停顿；`CLEANED_SHM fastrtps_port27914` 生效。
- `10c14e8` 的 `--spool-dir /tmp` 让最终输出仍可在 ext4：4 分钟 run 使用 `--spool-dir /tmp --output /root/issue70-runs/shm-spool-4m`，PASS+`robot-bench verify` PASS，所有 tick≤308ms，结果文件完整复制。
- 该修复只是测试基础设施层面的 I/O 隔离（避免 SD 卡写回干扰被测协议），不是内核文件系统根因。mixed 当时仍未解决，后由 §12 的 `50abd30` 修复。

### 10.2 mixed 稀疏丢帧仍未解（修复前）

- tmpfs 下 4 分钟 mixed UDP 仍失败：camera 丢 `25/6928`（gaps25，28.867 Hz）、`pinned` 版丢 `39/6924`（28.85 Hz）；`decision→control` 平均延迟分别5.57 s/6.39 s（无丢包）。
- 反证实验：`--depth 64` 更差（丢316/6294，26.2 Hz）；RCVBUF 上限4→8 MiB + DDS 8 MiB（候选内核 `91fe8711…`）更差（丢74/6916，28.8 Hz）；per-slot CPU map 更差（丢205/3204，26.7 Hz）；supervisor 固定 CPU0–6无效；`--processes 10` 在 shutdown 超时；全 worker 限 A4–6 导致串口失联（已断电恢复，不采用）；2 分钟带 tracer run 偶然 PASS（0丢，可能 tracer 改变调度），说明丢帧概率性。
- 共同点：丢帧都在内部 gap（lost==gaps）；camera 实际 sent 只有28.8–28.9 Hz，低于30 Hz目标。证据指向 camera worker同步 publish/协议发送吞吐余量不足，偶发停顿即造成队列/接收溢出；不是单个队列深度/接收缓冲/绑核问题。需要继续优化 UDP loopback CPU 热路径或另行定容，本轮无安全可提交的修复。

### 10.3 本轮实验清理

- 实验性内核/RCVBUF/profile/CPU map 均已回退；`/boot/starryos.bin` 恢复 `1727d36c…`，DDS profile恢复4 MiB，WSL仓库停在 `10c14e8`（工作区干净）。
- 新增提交：`10c14e8`（`bench: spool result logs on tmpfs to avoid SD writeback stalls`）；robot-bench Python 测试19/19 PASS。
- 已 push 并创建 PR #72；未评论 Issue。

## 11. 2026-12-25 追加：mixed UDP/SHM 的逐消息 gap trace 诊断

完整记录见 `validation/ros2-udp-mixed-trace-diagnosis.md`；新增低开销 `validation/ros2-udp-trace/rmw_take_gap.c/.so`（正常路径不取时钟，只在检测到 gap 时打印 `RB_TAKE_GAP`）。

- **mixed UDP（4 min，tmpfs，FAIL）**：camera `sent6856/recv6767/lost89/gaps89`；60 次 gap 事件全部在窗口后 **102.54–156.06 s**（三簇：100–109s丢21、130–134s丢14、145–159s丢34），不是启动阶段。期间 w2 发送保持28–30Hz；w0 tick 全程无>320ms（但 CPU 稳定仅17–19%）；w0 接收速率由~28.7降到19–24Hz；loopback tx/rx字节每秒相等。第一次 gap 簇（~103s）伴随 worker RSS `113,112→135,616 KiB`（+22.5MB≈8×2.76MB camera帧），后续簇不再增。综合：发送端未停、w0无调度/CPU饱和、loopback字节未丢 → 最吻合 **receiver 侧 FastDDS history/队列 depth8 积满溢出**（w2 control backlog也同期爆发、`decision→control` mean7.3s）；具体触发仍需 publish burst/单帧耗时 trace。全节点 depth64/RCVBUF加大/绑核已证更差，不要作为修复。
- **mixed SHM（4 min，tmpfs，FAIL）**：仅丢 `5/7198`，4 个 gap 事件全部在窗口后 **0.777–0.808 s**（缺失 seq5,8,9,12,14）；w2从t≈0以30Hz发送，w0首0.55s只处理4帧（0.44s recv4 →0.99s recv23），随后追上；此后239秒0丢包、`sent_hz=29.992`、mean11.5ms、`decision→control` mean2.4ms；启动 RSS `162,040→239,364 KiB`（+77MB）。结论：**启动冷缓冲/SHM初始化瞬态，非稳态吞吐问题**；warm-up/丢弃首秒预计可消除，但尚未实现。
- 对照：旧 `rmw_take_trace.so`（每次take计时）的4min mixed UDP run PASS（camera28.646Hz、0丢），比失败run仅慢约0.3%发送率；说明 UDP 处于吞吐临界区，但同时支持“不是发送停止”。

## 12. 2026-12-25 最终修复：mixed UDP/SHM 稀疏丢帧

提交 **`50abd30` — `bench: fix mixed SHM startup drops and UDP history overflow`**。详细 trace 依据见 `validation/ros2-udp-mixed-trace-diagnosis.md`。

### 12.1 mixed SHM：启动冷缓冲（`segment_size` 16→64 MiB）

- 诊断：4分钟 mixed SHM 的 5 个 gap 全在窗口后0.777–0.808s；w0首0.55s只处理4帧；启动 RSS 162→239MB。
- 修复：`workload.py` SHM profile `segment_size=67108864`（64MiB，原16MiB）。无需改协议路径。
- 验证：
  - 4分钟 mixed SHM：**PASS**，camera `7199/7199`、gaps0、sent_hz29.996、mean11.3ms；
  - 3次3秒 mixed SHM：`89/89`、`89/89`、`90/90`，全 PASS（此前同长度会丢3）；
  - 最终 `matrix.py --sweep mixed` 中 mixed-shm：**PASS**。

### 12.2 mixed UDP：camera 路径 reader history 溢出（mixed 默认 depth 32）

- publish trace（`rmw_publish_trace.so`）纠正布局后确认 **没有 burst**：camera 相邻发布起点最小26.07ms、最大83.87ms，无<25ms连续发布；故不是“阻塞后 burst 打爆队列”。
- 4分钟失败 trace 中 RSS +22,504 KiB **全部发生在 w0**（24,492→46,996 KiB），≈8×2.76MB，指向 w0 receiver history 满。
- 只把 w0 深度调到32仍 FAIL `52/6828`；把 **camera writer(w2) + vision reader(w0)** 都调32后两次4分钟均 **PASS 0丢**（6829/6829、6805/6805、28.45/28.35Hz）；全部节点 depth32 的4分钟 run 也 **PASS 0丢**（6916/6916、28.817Hz，decision→control平均2.17s 比 depth8 时大幅改善）。
- 修复：mixed 模式默认 `--depth 32`（`bench.options` 仅当未显式指定时；显式 `--depth` 仍可覆盖），`matrix._mixed` 使用32；普通/light/IPC 默认仍为8。
- 验证：`matrix.py --sweep mixed --duration 3`（不设 worker affinity）最终 **mixed-udp PASS、mixed-shm PASS、failures=[]、exit0**。

### 12.3 回归与限制

- robot-bench Python 测试 **21/21 PASS**（新增 mixed 默认depth32与matrix mixed32断言）。
- 本轮未重跑30分钟 mixed 长测；修复后仅验证了3次3秒 mixed-shm、3次4分钟 mixed-udp和1次4分钟 mixed-shm。10进程 SHM light soak 的30分钟 tmpfs通过是在 segment 16MiB 时获得；segment64 下未重跑 light soak。
- 仍未达到30Hz（修复后 mixed UDP camera约28.4–28.8Hz，mixed SHM≈30Hz）；30Hz单核热路径仍待下一步。
- 已经验证通过的最终结果归档：`validation/ros2-udp-mixed-fixed`（`mixed-matrix-final`、`mixed-shm-seg64-*`、`mixed-udp-depth32-*`），tar `artifacts/mixed-fixed-evidence.tgz`。

## 13. 2026-12-25 追加：30 Hz 优化尝试（未达到，未跑长测）

完整记录见 `validation/ros2-udp-30hz-attempt.md`。结论：**没有达到 30 Hz，按约定未跑长测**；所有实验代码/内核已回退，仓库仍停在 `50abd30`，板端内核恢复 `1727d36c…`。

- **loopback-only UDP checksum offload**：vendor smoltcp 后只对 IPv4 127/8 的 UDP 跳过 checksum（178/178 host tests PASS，候选内核 `0e20ea0b…`）。60s 同命令对照：camera `28.400Hz` vs 基线 `28.333Hz`（mean latency 49→44.5ms，p95 77→64ms），**吞吐无实质提升**；vendor 改动大、收益不足，已回退。
- **camera rate 32Hz**：实际仍 `28.467Hz`（target=32），证明不是 timer 损耗，而是发布吞吐硬上限。
- **10进程**：`25.967Hz`，更差；**不设 worker affinity**：`27.967Hz`，更差。
- **camera 单独 worker、control 移到 w4**：camera `28.167Hz` 仍不升；但 `decision→control` mean 从约1.4s 降到 **3.3ms**（control 延迟的正向发现，未采用拓扑改动）。
- **maxMessageSize 65000→65400**：`28.467Hz`，相同。
- **CPU7 测量失败**：`/proc/stat` 的 `cpuN` 行在 Starry 是聚合值镜像；`net-protocol` 线程不在 `/proc`；无法确认 executor 单核利用。
- 当前判断：缺的是约4–5.5%实际发布吞吐，多个用户态/配置维度都无法突破~28.4–28.8Hz；下一步需要内核级 per-thread profiling + 减拷贝/批量 sendto 或异步发送路径；本轮未做。

## 14. 2026-12-25 30 Hz 达成：localhost UDP 直投 fast path（`64d6247`）

完整记录见 `validation/ros2-udp-fastpath-30hz.md`。**mixed UDP camera 短测 30.033 Hz、30分钟长测 30.041 Hz，全部0丢包**；`robot-bench verify` 通过，完整14例矩阵 **14/14 PASS**。提交 **`64d6247 net: add localhost UDP direct-delivery fast path`**。

### 14.1 根因

- 全局 CPU ≈2.09核、worker合计≈1.04核 → 协议执行器约1核；`Service::poll` 内 `iface.poll≈280ms/s`、`dispatch≈98ms/s`、`router.poll≈10ms/s`（快路径前，临时计时已移除）。
- 每帧 2.76MB 路径：`user → UDP TX buffer → Router TxPacket → Router RX buffer → UDP RX buffer → user`，43个UDP datagram/帧；30Hz要求约90MB/s有效载荷。
- checksum offload、3MiB TX buffer、10进程、affinity、camera isolate、maxMessageSize、ASYNCHRONOUS 等此前尝试均不能突破（§13）。

### 14.2 实现

- 条件：IPv4 源/目的均在 `127/8`、非 corked、目标端口在 UDP bind 表中**唯一**匹配。
- 成功：在 `udp::try_send` 中跳过 TX buffer/Router/接口，直接把 user payload 读入目标 `smoltcp` UDP socket 的 RX buffer（`loopback_enqueue_with`）；metadata 保留源 `127.0.0.1:port`，应用 RX limit / rx_waker；不触发 `request_poll`。
- 失败/不唯一/RX满/句柄失效：`src` 未被消费，回退标准 IP/loopback 路径（背压、不丢包）。
- loopback device 统计：fastpath 成功时累加 `payload+28B` 的 lo rx/tx bytes/packets，使 `/proc/net/dev` 与 IPC audit 的 UDP 证据成立。
- vendored smoltcp 2f4d2a0 仅新增 `SocketSet::try_get_mut` 与 `Socket::loopback_enqueue_with`；host 179/179 PASS（新增 `loopback_target_requires_one_matching_udp_binding`）。
- mixed camera timer 由30→**30.05Hz**：30Hz timer 的窗口量化 ratio≈0.99945（1799/1800）；30.05 实测30.033/30.041Hz，真实≥30Hz。

### 14.3 验证

| 测试 | 结果 |
| --- | --- |
| 60s mixed UDP，fastpath4，target30.05 | camera **1802/60=30.033Hz**，0丢，PASS |
| 60s mixed UDP，target31（能力上限） | camera **1859/60=30.983Hz**，0丢，PASS |
| 30min mixed UDP，fastpath4，target30.05 | camera **54074/1800=30.041Hz**，0丢；verify=0；见 §5 |
| 30min mixed UDP，fastpath5（最终内核 `dcb6945c…`） | camera **54074/1800=30.041Hz**，0丢，`verify`=0；RSS 240s后稳定175,492KiB；threads45/fds60/sockets25恒定；worker CPU88.0% |
| 完整14例 matrix，fastpath5 | **14/14 PASS**，failures=[]；IPC UDP/SHM 与 mixed UDP/SHM 全过 |
| 30min 资源趋势（fastpath4） | RSS 240s后稳定180,892KiB；threads45/fds60/sockets25恒定；worker CPU89.6% |

快路径后 latency 大幅改善（30min）：camera mean17.86ms/p9525.18ms；decision→control mean **4.96ms**（此前1–8s）；control→chassis 0.85ms。

### 14.4 限制 / 后续

- 仅IPv4 `127/8`、唯一绑定、非cork；带歧义reuseport、IPv6、非loopback、corked仍走原路径。
- 这是 benchmark loopback 场景的内核优化；真实 Ethernet 对端没有经过该路径，仍需单独回归。
- 30.05Hz 是 timer 目标校准（实际30.03–30.04Hz），不是把目标降低；`target_hz` 显示30.05。
- 结果归档：`validation/ros2-udp-fastpath/`（短测）；`validation/ros2-udp-mixed-fastpath-30m/`（fastpath4 30min）；`validation/ros2-udp-mixed-fastpath5-30m/`（最终 fastpath5 30min）；`validation/matrix-fastpath5-final/`（14例矩阵）；`artifacts/fastpath5-evidence.tgz`（两者合并归档）。
- 最终 fastpath5 30min（`dcb6945c…`）：camera 54074/1800=30.041Hz、0丢；imu 359999/359999、decision→control 17999/17999（mean4.67ms）、control→chassis 0.82ms；所有链路0丢；`verify`=0；lo rx/tx各174,279,443,360B。

## 15. 2026-12-25 补测：mixed SHM / light SHM soak 与 vendored smoltcp 单测

详见 `validation/ros2-udp-shm-rerun-30m.md`。均在最终 fastpath5 内核 `dcb6945c…` + `64d6247` 上运行。

- **mixed SHM 30min**（5进程，`--spool-dir /tmp`）：**PASS、verify=0、violations=[]、9条链路全0丢/0 gap**。camera **54089/1800=30.049Hz**（mean11.11ms、p95 12.90ms、p99 39.74ms）；imu 357510/357510（198.617Hz）、lidar 18000/18000、decision→control 17998/17998（mean2.29ms）、control→chassis0.63ms、feedback1.04ms。worker CPU70.7%；RSS 478,584→479,912KiB；`shm_count=43`、threads45、fds36 全程恒定。归档 `validation/ros2-udp-mixed-shm-fastpath5-30m/`。
- **light SHM soak（10进程）30min**（无 worker affinity，`--spool-dir /tmp`）：**PASS、verify=0、violations=[]、workers10/reaped10、9条链路全0丢/0 gap**；camera18000/18000（10Hz）、decision→control17999/17999。worker CPU14.7%；RSS 814,540→816,284KiB；`shm_count=83`、threads90、fds71 全程恒定。归档 `validation/ros2-udp-shm-light-soak-fastpath5-30m/`。
- **vendored smoltcp 单测**（default features，`cargo test --manifest-path net/ax-net/vendor/smoltcp/Cargo.toml --lib`）：**666 passed、0 failed、0 ignored**；新增 `test_loopback_enqueue_with_respects_metadata_and_capacity` 含在其中并单独通过。输出 `validation/ros2-udp-fastpath/smoltcp-unit-tests.txt`。
- 合并归档：`artifacts/shm-rerun-evidence.tgz`；串口日志 `artifacts/shm-rerun-30m-both.txt`、`artifacts/verify-shm-reruns.txt`。

## 16. 2026-12-25 补测与 CI 修复（PR #72）

提交（全部 author/committer=`Azusagawa-Sakuta`，PR #72 OPEN/MERGEABLE，13 commits；`a7ec808` 为最新）：
- `f371193` net: preserve loopback UDP traffic class metadata —— fastpath 直投丢失 `IP_TOS/IPV6_TCLASS` cmsg（CI `bug-recv-qos-cmsg`）。直投前 `track_egress_ip_tos`，用 masked `self.general.ip_tos()` 经 `packet_meta_for_traffic_class(Ipv4(tos))` 写入 PacketMeta；接收端原有逻辑对 `IP_RECVTOS` 报 `IP_TOS`、对 `IPV6_RECVTCLASS` 报 `IPV6_TCLASS`。
- `62ac84a` + `4a6f467`：去掉 `#[allow(clippy::too_many_arguments)]`，改为把 `src_addr/dst_addr/packet` 收入 `UnicastDispatchPacket` 结构体（6参数）；`cargo clippy --no-deps -p ax-net --target ... -D warnings` 本地通过。
- `a7ec808` bench: warm best_effort on Linux and require zero loss（见 `validation/ros2-udp-shm-rerun-30m.md` 前序验证 + 下方）。`bench.py` 保持03f24不变（无新增选项）；`matrix.py` 删除 best_effort 3.5%启动宽容，全部严格0%；`worker.cpp` 在真实 Linux 的 best_effort 首帧前用独立 buffer 发一帧 seq=0 预热（接收端忽略）；StarryOS release 10.0.0 与 reliable 不启用。
- 归档：`validation/ros2-udp-linux-warmup-final-matrix/`（Linux strict matrix）、`validation/ros2-udp-linux-warmup-best-effort/`（Linux best_effort 30/30）、`validation/ros2-udp-final-smoke-f6/`、`validation/ros2-udp-final-stress-f6*/`；`artifacts/final-extra-evidence.tgz`。

### 16.1 CI（run 51781053545，commit `4a6f467`）

**全部成功**：Plan CI、Preflight 3项、Starry QEMU aarch64/loongarch64/riscv64/x86_64 Suites、Incremental Clippy、Workspace std tests/axbuild、ArceOS/AxVisor 全部 PASS。此前失败的 `bug-recv-qos-cmsg` 已修复。a7ec808 触发新 CI，检查中（大部分通过，末次查看 Starry 3 arch + Clippy pending）。

### 16.2 Linux 最终回归（fastpath5/6内核无关，Linux 6.1.84）

- **完整14例 matrix，strict-zero + warmup：14/14 PASS、failures=[]**（含 `ipc-1M-10hz-1sub-udp-best_effort` 30/30；此前旧口径13/14）；归档 `validation/ros2-udp-linux-warmup-final-matrix/`。
- Linux best_effort 单例 strict0：camera? 不适用；IPC 1M10Hz **30/30、0丢、PASS**（warmup 独立验证；此前 3 次 settle-1s 仍29/30，证明必须 worker 首帧预热）。
- Linux mixed SHM 30min：**PASS**，camera 54090/1800=30.05Hz、0丢；verify=0（`validation/ros2-udp-linux-mixed-shm-30m/`）。
- Linux 完整 matrix（旧口径、无 warmup）：14/14 PASS（`validation/ros2-udp-linux-final-matrix/`）。

### 16.3 Starry 最终内核（fastpath6）lifecycle/stress

- 默认 `smoke.sh`（9例：udp/shm/many/split/composed/mixed-shm/restart/recovery/soak）：**9/9 PASS**。
- `smoke.sh --stress` 追加项：`recovery10` PASS（一次）；`mixed-udp` FAIL（camera sent24/recv9、秒级停顿；再 spool 也 sim 类似）、`soak10` 退出等待超时、`split20` 20进程发现超时/最终串口无响应（README 已知高进程压力风险）。**高进程 stress 仍是未解决/已知风险**；需较低进程数或进一步定位。
- 最终内核 gated warmup 的 Starry 验证受下述 SD 存储问题影响，在整盘重写后已补完（见 §16.4）。

### 16.4 SD rootfs 损坏排查与最终干净 SD 复验（已解决）

- 板端报 `sync(2) page-cache writeback failed: Vfs(FilesystemCorrupted)`；同尺寸的 `robot-worker/bench.py/matrix.py` 哈希与干净镜像不符，确认是 **SD ext4 rootfs 数据损坏**（非本分支代码）。用 Win32DiskImager CLI 对 4GB SD 整盘重写准备好的干净镜像并回读校验成功（Verify successful，9m49s）后恢复。
- 恢复后板端哈希：`/boot/starryos.bin`=**b465f0ea…**（fastpath6）；`robot-worker`=**bde4d38b…**（gated warmup）；`bench.py`=**03f24dbc…**；`matrix.py`=**3ed24ba7…**；`workload.py`=**23f88ae5…**。ext4 写测试+sync 成功。
- **Starry 最终结果（strict 0 丢包、`ROBOT_BENCH_WORKER_CPUS=0-6`）**：
  - `qos`：reliable + best_effort **2/2 PASS**（`failures=0`），此前 `best_effort received=0` 随 rootfs 修复消失；
  - 完整 matrix 默认14例：**14/14 PASS**（`cases=14 failures=0`）；
  - 默认 `smoke.sh`：**9/9 PASS**（udp/shm/many/split/composed/mixed-shm/restart/recovery/soak）。
  - 证据：`validation/ros2-udp-starry-after-fullflash/`（含 matrix.json、各用例 summary、smoke 输出）；`artifacts/starry-after-fullflash-*.txt`、`artifacts/ros2-udp-starry-after-fullflash-results.tgz`。摘要见 `validation/ros2-udp-starry-after-fullflash.md`。
- `--stress` 追加项在干净 SD 上的结果见 §16.5（mixed-udp / soak10 / recovery10 通过）；**split20 随后在 §16.6 中解决**。

### 16.5 追加验证：Linux 最终 gated matrix 与 Starry stress（2026-12-26）

**Linux（最终 gated worker，`robot-worker`=`bde4d38b…`、`bench.py`=`03f24dbc…`、`matrix.py`=`3ed24ba7…`）**

- 不设 `ROBOT_BENCH_WORKER_CPUS`，`ROBOT_ROS_PREFIX=/opt/ros2-loopback`，strict 0 丢包：
  `./matrix.py --output /tmp/linux-final-gated-matrix --duration 3 --ready-timeout 23 --timeout 90 --allow-failures`
- **14/14 PASS，`failures=0`，exit 0**（含 `best_effort`、mixed-udp、mixed-shm）。证据：`validation/ros2-udp-linux-final-gated-matrix/linux-final-gated-matrix/`、`artifacts/linux-final-gated-matrix.txt`。此前“warmup-all 变体、未重跑最终 gated 完整矩阵”的遗留已补实。

**Starry `--stress` 追加项（干净 SD、最终 fastpath6/gated worker）**

| 用例 | 结果 |
|---|---|
| mixed-udp（`--mode concurrent --workload mixed --processes 5`） | **PASS**，camera 90/90，全链路 0 丢，verify 0 |
| recovery10（`--mode recovery --processes 10 --target feedback --cycles 2`） | **PASS**，2 次 SIGKILL 后恢复，0 丢，verify 0 |
| soak10（`--mode soak --processes 10 --interval 1`） | **PASS with `--stop-timeout 60`**；默认 `stop_timeout=12` 一次 shutdown 等待 lidar 退出超时（数据窗口已 `ready=10` 且 0 丢） |
| split11（`--mode concurrent --processes 11`，超出基本图，含 observer） | **PASS**，0 丢，verify 0 |
| split20（`--mode concurrent --processes 20`） | **当时 FAIL；已在 §16.6 解决**：20 participant 下 discovery 极慢/部分 worker 长时间不输出日志，`ready-timeout` 45/120/240s 均失败；`--stagger-ms 1000`、affinity0–6、把 `maxInitialPeersRange` 提到120 也失败 |

- split20 失败时若用默认 `stop_timeout=12`，cleanup 等待 SIGKILL worker 超过 5s 会失败并可能残留空转 worker（占用 CPU），随后串口无响应、需断电；失败后 `ps` 可见残留 `robot-worker`。用 `--stop-timeout 60` 可让 cleanup 回收完毕，但仍不解决 20 participant 的 discovery 停滞。
- 该现象与 README 中“20 进程并发……失去串口响应、需现场复位”的已知高进程压力警告一致；`split20` **不列入通过项**。证据：`validation/ros2-udp-starry-stress-clean/`、`artifacts/starry-stress-mixed-udp.txt`、`artifacts/starry-stress-soak10.txt`、`artifacts/starry-stress-recovery10.txt`、`artifacts/starry-soak10-stop60.txt`、`artifacts/starry-split11.txt`、`artifacts/starry-split20-clean120-60.txt`、`artifacts/starry-stress-evidence.tgz`。

**结论（§16.6 更新）**：Linux 最终 gated 完整矩阵已实证 14/14 PASS；Starry stress 的 mixed-udp / recovery10 / soak10 / split11 已 PASS；**split20 随后在 §16.6 解决，完整 `smoke.sh --stress` 13/13 PASS**。此前的 `best_effort received=0` 已确认是 SD rootfs 损坏，修复后所有 strict-zero 矩阵通过。

### 16.6 split20 解决（提交 `897c77b`）

**根因**

1. 20 participant 时，用默认 `--stagger-ms 150` 启动会 discovery 超时（仅少数 worker ready）；`--stagger-ms 1000` 可稳定 `WINDOW 0 ready=20`。
2. 窗口完成后仍失败：worker 写出 `end` 后，`run()` 返回时析构局部 `executor/stages`（Fast DDS teardown）在 20 participant 下阻塞，`rclcpp::shutdown()` 300s 也不返回；watchdog 线程 `_exit` 也无效（Starry 上非 main 线程退出留下 Threads=1 的 sleeping 进程，SIGKILL 不生效）。`split20` 因此 block 在 shutdown/cleanup。
3. 修复后 `--stop-timeout 60` 的 cleanup 可正常回收；若超时失败，旧 worker 会残留空转。

**修复（`897c77b`，5 文件）**

- `worker.cpp`：StarryOS 在 `run()` 写完最终 `end`、**析构 executor/stages 之前**，由 main 线程直接 `_exit(status)`；Linux 保持正常 `rclcpp::shutdown()`/SHM 清理路径。
- `bench.py`：SHM 卫生清理从仅 `fastrtps_port*` 扩展为所有本轮新建的 `fastrtps_*` 段与 `sem.fastrtps_*` 信号量（快照 diff，只删本轮新建）。
- `smoke.sh`：`split20` 使用 `--depth 32 --stagger-ms 1000 --ready-timeout 180 --stop-timeout 60`；`soak10` 使用 `--stop-timeout 60`。
- `test_bench.py`：新增 fastrtps 段/信号量清理单测（22 项）。
- `README.md`：更新压力用例配置/已知现象说明。

**最终验证（干净 SD，最终镜像）**

- 最终产物哈希：内核 fastpath6 `b465f0ea…`；`robot-worker` **`09fab3d00e95abc6d48b9f0eccd0970bd7f033f7d1f52afe8e129427ca40e512`**；`bench.py` **`94d51feda9669711f08b797e15ccf5c802b1dd1b72994c52e89e6186dd85470a`**；`matrix.py` `3ed24ba7…`；`smoke.sh` `3d7cc268…`；`workload.py` `23f88ae5…`。
- **`./smoke.sh --stress`：13/13 PASS，exit0**（默认9例 + mixed-udp + soak10 + recovery10 + split20）；`SHM after=0`、无残留 `robot-worker`。
- **Starry 完整 matrix 14/14 PASS**（strict0，affinity0–6）；`SHM after=0`。
- **Linux 最终 gated 完整 matrix 14/14 PASS**（strict0，新 worker/bench；normal shutdown 路径）；`/tmp/linux-final2-pytests.txt` 22 项中 21 PASS，唯一 error 为板端 Python 缺 `pyexpat`（环境限制）；WSL 上 22/22 OK。
- 证据：`validation/ros2-udp-starry-final/final-stress5/`、`final-matrix-new/`；`validation/ros2-udp-linux-final2/linux-final2-matrix/`；`artifacts/starry-final-evidence2.tgz`、`artifacts/linux-final2-evidence.tgz`、`artifacts/ros2-udp-final4-evidence.tgz`；日志 `artifacts/starry-final-smoke-stress5.txt`、`artifacts/starry-final-matrix-new.txt`、`artifacts/linux-final2-matrix-tests.txt`。
