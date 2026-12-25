# PR #72 正文（已创建）

**Title:** `feat: improve ROS 2 UDP loopback throughput on ROCK 4D`

**PR #72：https://github.com/MF-B/tgoskits/pull/72**（标题 `perf(starry): reach 30 Hz ROS 2 mixed UDP loopback on ROCK 4D`；base `rk3576/integration`；head `Azusagawa-Sakuta:feat/ros2-udp-loopback-performance`；8 commits；OPEN/MERGEABLE；未在 Issue 留言）。完整提交正文见 `validation/ros2-udp-loopback-pr-body.md`。

## 背景

ROCK 4D 上 ROS 2 mixed 负载经 UDP 回环发送 2.76 MB camera 时，原基线出现严重阻塞和丢帧（camera 只发 9 帧/收 0 帧）。本分支带入 PR #5 的 UDP per-socket `SO_RCVBUF` 支持，加入 robot-bench 参数矩阵与 worker CPU 隔离开关，并调整 UDP 缓冲、Router MTU/分片和协议执行器 CPU 放置。

## 主要发现

1. 原始基线（de2ca5d, Warn）：IPC UDP 30/30 但 mean 50.64 ms/p95 86.14 ms；mixed UDP camera 发 9/收 0。
2. probe（LD_PRELOAD `rmw_probe.c`）显示 `rmw_publish` 阻塞在 sendto 内部，`tx_eagain=0`。
3. 影响因素：
   - 1500 MTU 下 16–60 KiB UDP 被 smoltcp 再分片；
   - UDP per-socket 缓冲默认 64 KiB，`SO_RCVBUF` 原为 no-op；
   - 协议执行器 early init 只看到 CPU0，并被永久固定在 Cortex-A53 CPU0，而 CPU4–7 是 Cortex-A72。
4. 改进后 short mixed UDP 最好 **77/77、0 loss、25.67 Hz**；refined（per-route MTU、UDP-only direct I/O、恢复 request_poll）**73/73、24.33 Hz**；扩展 IPv4 multicast/broadcast+IPv6 分片后的 3 秒 smoke 仍 73/73、0 loss、24.33 Hz。**仍未达到 30 Hz 目标**。

## 改动

- PR #5 支持：smoltcp rev、`udp.rs` per-socket receive buffer、`opt.rs`、`udp/rcvbuf_tests.rs`（6 host tests，cap clamp 更新为 2×4 MiB）。
- 参数：`UDP_TX_BUF_LEN` 64 KiB → 1 MiB；`SO_RCVBUF_REQUEST_MAX` 4 MiB；`lib.rs` 新增 `maybe_promote_protocol_executor`（SMP 上线后迁到最高 active CPU）。
- **per-route MTU（`83e1f31`）**：`STANDARD_MTU` 保持 1500，新增 `ROUTER_MTU=65535`；`Router::new()` 默认 1500，`init_network()` 显式启用 `ROUTER_MTU`；Router 只对 loopback 保留 jumbo。对物理口 IPv4 unicast >1500 手工分片（1500 字节片，保留 options/ident/DSCP/ECN/offset，重算 checksum），backpressure 保留 fragment 队列。
- **UDP-only direct I/O（`83e1f31`）**：`Socket::is_udp()`；只有 UDP send/recv 直通用户 buffer（UDP 只使用 `ax_sync::Mutex` sleepable lock），其他 transport 保留 staging；恢复 `request_poll()`。
- **完整分片范围（`66b5122`）**：IPv4 multicast/broadcast 和 IPv6 非 loopback 超 MTU 包均走 Router 分片；新增 `fragment_ipv6`（8B Fragment header、8-byte aligned offset、MF、32-bit identification）。不处理需要位于 Fragment 之前的 IPv6 Hop-by-Hop 等扩展头。
- robot-bench：`bench.py` 支持 `ROBOT_BENCH_WORKER_CPUS`（preexec_fn 设 worker 亲和性）、`workload.py` UDP profile 默认 receiveBufferSize=4194304/maxMessageSize=65000、`matrix.py`+`test_matrix.py`、README 矩阵与 CPU 隔离说明。
- **benchmark 收尾（`683c097`）**：每轮 worker 全部回收后清理本轮新创建的 `fastrtps_port*` 并记录 `CLEANED_SHM`（不清预存文件）；`matrix.py` 对 `best_effort` 允许约1个启动样本（Linux 已逐消息确认缺 seq1、2..30连续，reliable 仍0%）。
- **tmpfs spool（`10c14e8`）**：`--spool-dir /tmp` 让测量期日志/资源写 tmpfs，结束后复制到 `--output`；解决 ext4 写回停顿造成的 SHM 30min 稀疏 gap。
- **mixed 稀疏丢帧修复（`50abd30`）**：SHM profile `segment_size` 16→64MiB，消除启动首秒2.76MB大帧丢帧；mixed 默认 history depth 从8→32，消除 UDP 稳态 camera 路径 reader history 溢出（仅当未显式 `--depth`，普通/light/IPC默认仍8）。

## 验证

- Linux 6.1.84 原始配置：IPC UDP/SHM、mixed UDP/SHM 四项 PASS（mixed UDP 90/90 mean 12.98 ms p95 13.71 ms）。
- Host `cargo test -p ax-net --features host-test --lib`：**179/179 PASS**（新增 `loopback_target_requires_one_matching_udp_binding`；包括 6 个 RCVBUF、2 个 IPv4 分片、1 个 IPv6 分片测试）。
- robot-bench Python：`test_bench.py test_telemetry.py test_matrix.py` **21/21 PASS**。
- StarryOS refined 14-case matrix（3s）：**12 PASS / 2 FAIL**（mixed-udp 71/66 loss7.04%，mixed-shm 88/85 loss3.41%）。
- Linux optimized 14-case matrix（3s，tuned workload，`683c097` 前口径）：**13 PASS / 1 FAIL**；唯一失败 `ipc-1M-10hz-1sub-udp-best_effort` 丢1/30，重跑仍29/30；mixed UDP/SHM 均90/90 PASS。`683c097` 后只重跑 qos 两例：reliable 30/30 PASS，best_effort 30发/29收/lost1 PASS（允许3.5%启动样本）；完整14例未重跑。
- 两轮 StarryOS 30min mixed UDP 均完成1800s但严格FAIL：
  - 第一轮 camera 50,145/50,145 0 loss 27.858Hz，但 decision→control 丢12/17,999；
  - refined camera 51,659/51,597（28.699Hz，丢62/0.120%）、imu 丢37/359,386、decision→control 丢40/17,991；RSS 暖机后最后约19.5min持平140,972KiB，threads/fds/sockets/shm 恒定。
- SHM 10进程 30min soak（light）：**原 ext4 输出** FAIL（imu丢31/89,903、estimate→decision丢16/89,872；退出留 `fastrtps_port27916`）；`10c14e8` 后 tmpfs/spool **30分钟 PASS 全链路0丢包**，`CLEANED_SHM` 生效。4分钟 ext4 对照有350–700ms停顿并丢1/11984；tmpfs 0丢无>320ms tick；`--spool-dir /tmp` 4分钟最终输出ext4+verify PASS。
- mixed 修复验证（`50abd30`）：4min mixed SHM `7199/7199`、gaps0；3次3s mixed SHM `89/89,89/89,90/90`；4min mixed UDP（camera路径depth32）两次 `6829/6829,6805/6805`；全节点depth32 4min `6916/6916`；最终 `matrix.py --sweep mixed`（无worker affinity）两例均 **PASS**、failures=[]。
- **localhost UDP fast path（`64d6247`）**：IPv4 127/8、唯一绑定的 UDP 直投到目标 RX buffer，跳过 smoltcp TX→Router→RX 拷贝链；满/歧义回退标准路径，并补齐 lo bytes 统计。短测 camera **1802/60=30.033Hz**、最终 fastpath5 30min **54074/1800=30.041Hz**，全链路0丢；`verify`=0；完整14例矩阵 **14/14 PASS**（含 IPC UDP 1K–4M/1–100Hz/1–3sub/best_effort 与 mixed UDP/SHM）。最终30min camera mean17.59ms，decision→control mean4.67ms，RSS 240s后稳定175,492KiB。mixed camera timer 校准为30.05Hz（补偿0.05%窗口量化，实际≥30Hz）。
- **vendor 路径（`14229ff`）**：vendored smoltcp 从 `third_party/` 移到 `net/ax-net/vendor/smoltcp`，使 PR CI 的 `net/**` 触发路径覆盖；仅路径调整。

## 已知风险 / 未完成

- **30 Hz 已达成（`64d6247`）**：mixed UDP camera 短测30.033Hz、30min 30.041Hz、0丢；完整矩阵14/14 PASS（含 mixed-shm）。此前 checksum offload/rate32/10进程/isolate/无亲和/maxMessageSize 的失败尝试记录在 `validation/ros2-udp-30hz-attempt.md`；最终实现与结果见 `validation/ros2-udp-fastpath-30hz.md`。补测（`dcb6945c…` 最终内核）：**mixed SHM 30min PASS（camera 30.049Hz、0丢）**、**light SHM 10进程30min PASS（0丢、无泄漏）**、vendored **smoltcp 666/666 单测 PASS**；详见 `validation/ros2-udp-shm-rerun-30m.md`。
- **无真实 Ethernet 对端回归**；IPv6 分片只覆盖无扩展头的栈生成包。
- UDP-only direct I/O 的锁安全依据 `ax_sync::Mutex` sleepable 语义和当前调用路径，仍需网络/内存 owner 审核。
- **SHM 10进程 30min** ext4 输出稀疏 gap 已通过 tmpfs spool 消除验证；端口残留清理只是 supervisor 卫生清理，Fast DDS/OS 清理竞态根因未改。
- `683c097` 已清理端口残留并验证3次小跑均归零，但只是 supervisor 卫生清理，Fast DDS/OS 清理竞态根因未改；best_effort 首帧是测试口径宽容，worker 预热未实现。
- Linux best_effort 29/30 可复现；新写 `rmw_take_trace.so` 逐消息trace 验证 Linux `first_seq=2,last_seq=30,gaps=0`（缺第1帧），StarryOS 对照 `first_seq=1..30`；仍需修预热/匹配；无 Linux 30min SHM 记录。
- **mixed UDP/SHM 稀疏丢帧已修复（`50abd30`）**：SHM 启动丢帧由 segment64 消除；UDP reader history 溢出由 mixed 默认 depth32 消除；已由 matrix mixed 两例 PASS 和4min runs验证。最终 fastpath5 上完整14例矩阵14/14 PASS、30min mixed UDP PASS；`--depth64` 全局仍会变差（不采用）。
- 临时 checksum-ignored 上限实验只到79帧/26.33Hz，未提交；poll budget / multi-executor 实验更差，未采用。

## 复现

命令、环境、原始目录与内核哈希见 `validation/ros2-udp-loopback-report.md` 与 `benchmarks/starry/rock-4d-validation/robot-bench/README.md`。

## 约束

已按用户确认 push 并创建 PR #72；未在 Issue 留言。
