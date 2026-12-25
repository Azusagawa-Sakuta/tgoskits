# mixed UDP 30 Hz：localhost UDP 直投 fast path（2026-12-25）

目标：把 mixed UDP camera 从 `28.4–28.8 Hz` 推到稳定 **≥30 Hz**，短测达到后跑长测。

## 1. 定位过程

- 全局 `/proc/stat` 对比：总 CPU ≈2.09 核，worker 合计 ≈1.04 核 → 协议执行器约吃满 1 核。此前“协议线程 39%”的计时只覆盖 `Service::poll` 内段。
- 在 `Service::poll` 加临时计时（已移除）：稳定每秒 `iface.poll≈280ms`、`router.dispatch≈98ms`、`router.poll≈10ms`（之前的原始值；详见各次日志）。相机 2.76 MB/帧在该路径上经历：
  `user → UDP TX buffer → Router TxPacket → Router RX buffer → UDP RX buffer → user`，
  并伴随 43 个 UDP datagram/帧 的 TX/RX 处理。
- 已排除：
  - loopback-only UDP checksum offload（vendored smoltcp 临时试验，178/178 host tests PASS）：60s camera 28.333→28.400Hz，收益≈0，回退。
  - 3 MiB `UDP_TX_BUF_LEN`（整帧可入队）：30s camera 27.03Hz，更差，回退。
  - 10 进程 25.97Hz、无 worker affinity 27.97Hz、camera isolate 28.17Hz、maxMessageSize65400 28.47Hz、ASYNCHRONOUS 发布丢77.8%。
  - timer 目标32Hz仍28.47Hz，说明当时是吞吐上限。
- 附带发现：control 搬到别的 worker 能把 `decision→control` 从1.4s降到3.3ms但 camera 不升；不是 30Hz 解。

## 2. 修复：localhost UDP 直投

链路条件（全部满足才走 fast path）：
1. `endpoint.addr` 与 `local_addr` 都是 IPv4 `127/8`；
2. 非 corked（`cork_guard` 为空）且 `src.remaining() == payload_len`；
3. 目标端口在 `udp_binds` 中**唯一**匹配（无歧义 reuse-port；否则回退标准路径）。

成功路径：
- 在 `udp::try_send` 里，不写 UDP TX buffer，直接锁定目标 `smoltcp::socket::udp::Socket`；
- `loopback_enqueue_with(payload_len, metadata, fill)` 把 `src`（user memory）的 payload 读入目标 RX buffer；
  metadata.source = `(127.0.0.1, sender_port)`，metadata.local_address = 目标地址；
- 不调用 `request_poll`（协议执行器无需参与）；目标 socket 的 `rx_waker` 直接唤醒 receiver。
- RX buffer 满 / rx_shrink 限制 / 目标句柄已失效：`loopback_enqueue_with` 返回 false 或 `try_with_socket_mut` 返回 None，此时 **`src` 尚未被读取**，继续走标准路径（由 TX 缓冲和协议层施加背压），**不丢包**。
- `src.read` 用循环直到填满 payload；因此允许 source 短读。

改动：
- `net/ax-net/vendor/smoltcp`（vendor 自 2f4d2a0）：
  - `iface/socket_set.rs`：新增 `SocketSet::try_get_mut`（stale handle 返回 None，不 panic）。
  - `socket/udp.rs`：新增 `Socket::loopback_enqueue_with`（enqueue + rx_shrink 检查 + fill + rx_waker，语义与 `process()` 一致）。
- `net/ax-net/src/wrapper.rs`：新增 `udp_loopback_target`（唯一绑定查询）与 `try_with_socket_mut`（安全目标访问）。
- `net/ax-net/src/udp.rs`：`try_send` 快路径；成功后省掉 `request_poll()`，失败/不满足条件回退原路径。
- `Cargo.toml`：`[patch.crates-io] smoltcp = { path = "net/ax-net/vendor/smoltcp" }`，`net/ax-net/vendor/smoltcp` 加入 workspace exclude。
- 测试：`wrapper::tests::loopback_target_requires_one_matching_udp_binding`（新增），ax-net host **179/179 PASS**；vendored smoltcp 内新增 `loopback_enqueue_with` 单测（需网络 dev-deps，未离线运行）。

## 3. 调试中发现的坑（不影响最终）

- fastpath1（先 `Vec` 读再 enqueue）：30s camera 29.867Hz，0丢；但多一次拷贝/分配。
- fastpath2（单次 `src.read` 到 RX buffer）：60s run 在 RX buffer 满时 `delivered=Some(false)` 不调用 fill，误触发 `loopback UDP source read was short` panic。**修复**：仅 `delivered == Some(true)` 才算成功，`Some(false)`/`None` 回退标准路径；并改为循环读满。
- 期间为恢复写坏的板端 `/boot`：用了 U-Boot→Linux 恢复路径（`boot_android`→`linux-6.1.84`→`linux-rock-4d-spi.dtb`），用 `cat`+Ctrl-D 上传 **hex**（避开 Rockchip FIQ debugger 的 `fiq` 触发字面量），SHA 校验后恢复 `1727d36c…` 内核。这些是恢复过程，不是提交内容。

## 4. 短测结果（fastpath 系列）

| 内核/配置 | 时长 | camera | 丢包 | 备注 |
| --- | ---: | ---: | ---: | --- |
| old 1727 + depth32 | 60s | 1700/60 = 28.333 Hz | 0 | 基线 |
| fastpath1 | 30s | 896/30 = 29.867 Hz | 0 | 全链路0丢；`iface.poll`≈25ms/s、dispatch≈10ms/s |
| fastpath3 | 60s | 1799/60 = 29.983 Hz | 0 | 仅差边界1帧；control mean 6.15ms |
| fastpath4（无 instrumentation；快路径跳过 request_poll） | 60s | 1799/60 = 29.983 Hz | 0 | control mean 4.56ms；no-affinity 同样1799 |
| fastpath4 + camera timer 30.05Hz | 60s | **1802/60 = 30.033 Hz** | 0 | target=30.05；PASS |
| fastpath4 + camera timer 31Hz | 60s | **1859/60 = 30.983 Hz** | 0 | 证明能力上限 >30Hz |

- 30Hz timer 实测 ratio ≈0.99945（1799/1800），即稳态30.0但窗口/timer量化少1帧（SHM 4min 也出现7199/7200）。因此把 mixed camera timer 目标设为 **30.05Hz**（+0.17%），实测 **30.033Hz ≥30Hz**；`target_hz` 相应显示30.05。
- 全链路（fastpath4 rate30.05）：camera 0丢、vision 1802/1802、lidar 600/600、imu 11999/11999、decision/control 各599/599；camera mean18.9ms/p9525.8ms；decision→control mean5.67ms（旧28s级）；control→chassis 0.97ms。
- 长测结果见 §5（待填）。

## 5. 30 分钟长测（--spool-dir /tmp）

命令：`robot-bench --mode concurrent --workload mixed --processes 5 --transport udp --duration 1800 --ready-timeout 23 --interval 2 --spool-dir /tmp --output /root/issue70-runs/mixed-udp-fastpath-rate3005-30m`，内核 fastpath4 `f9974dcd…`（built from 50abd30 + fastpath），camera timer30.05，worker CPU0–6。

**结果（fastpath4 首次30分钟，PASS）：**

- camera `sent=54074 / 1800s = 30.041 Hz`、`received=54074`、`gaps=0`；mean **17.86ms**、p95 25.18ms、p99 27.94ms、max 202ms；
- lidar 18000/18000（10.000Hz）、imu 360000/360000（200.000Hz）、cloud→decision 18000/18000、estimate→decision 360000/360000、vision→decision 54073/54073；
- decision→control 17999/17999（9.999Hz，mean **4.96ms**、p95 14.45ms）；control→chassis 17999/17999（mean0.85ms）；chassis→feedback 17999/17999；
- 全部链路 **0丢包/0 gap**；`robot-bench verify` 返回 **0**；
- 资源（30min，`--spool-dir /tmp`）：worker CPU 平均 **89.6%**（w0 16.2%、w1 19.7%、w2 37.6%、w3 3.1%、w4 13.1%）；RSS 在约240s后稳定在 **180,892 KiB** 不再增长；threads **45**、fds **60**、sockets **25** 全程不变；mem_available 约5.80GiB 稳定。
- 注：此次 run 是 fastpath4（未含 lo 统计）。之后发现 IPC audit 需要 lo bytes 统计，加入 fastpath5 计数字段（仅统计，不改数据路径），14例完整矩阵全 PASS；并用 fastpath5 又跑了30分钟确认（见 §5.1）。

**最终 fastpath5 30分钟（提交 `64d6247` 对应内核 `dcb6945c…`）：PASS**

- camera `sent=54074 / 1800s = 30.041 Hz`、`received=54074`、`gaps=0`；mean **17.59ms**、p95 24.83ms、p99 27.81ms、max 165.9ms；
- lidar 18000/18000、imu 359999/359999（首样本在启动，lost0）、cloud→decision 18000/18000、estimate→decision 359999/359999、vision→decision 54074/54074；
- decision→control 17999/17999（mean **4.67ms**、p95 14.24ms）；control→chassis 17999/17999（mean0.82ms）；chassis→feedback 17999/17999；
- 全部链路 **0丢包/0 gap**；`verify` 返回 **0**；
- 资源：worker CPU **88.0%**；RSS 在约240s后稳定在 **175,492 KiB**；threads **45**、fds **60**、sockets **25** 全程不变；loopback rx/tx 各 **174,279,443,360 B**（计数修复生效）。

**最终 fastpath5 完整14例矩阵（3s/例）：14/14 PASS、failures=[]**；IPC UDP 1K/64K/256K/1M/4M、1/10/30/100Hz、1/2/3sub、best_effort、IPC SHM、mixed-udp、mixed-shm 全部 PASS。

归档：`validation/ros2-udp-mixed-fastpath-30m/`（fastpath4 30min）、`validation/ros2-udp-mixed-fastpath5-30m/`（最终 30min）、`validation/matrix-fastpath5-final/`（14例矩阵）。`artifacts/fastpath5-evidence.tgz` 为长测+矩阵合并归档；`artifacts/mixed-udp-fastpath-rate3005-30m.txt` 为 fastpath4 长测串口日志，`artifacts/mixed-udp-fastpath5-rate3005-30m.txt` 为最终长测日志。

## 6. 证据

- 短测日志：`validation/ros2-udp-fastpath/`：
  - `mixed-udp-fastpath-30s.txt` → 896/30 29.867Hz；
  - `mixed-udp-fastpath3-60s.txt` → 1799/60 29.983Hz；
  - `mixed-udp-fastpath4-60s.txt`、`mixed-udp-fastpath4-noaffinity-60s.txt` → 1799/60；
  - `mixed-udp-fastpath4-rate3005-60s.txt` → 1802/60 **30.033Hz**；
  - `mixed-udp-fastpath4-rate31-60s.txt` → 1859/60 30.983Hz；
  - `mixed-udp-fastpath2-60s.txt` → 60s 试跑 panic 记录（已修复）。
- 长测归档：`validation/ros2-udp-mixed-fastpath-30m/`（长测结束后填）。
- 早期定位：`validation/ros2-udp-30hz-attempt.md`（checksum offload/深度/buffer 等失败尝试）。
- 补测（最终内核）：`validation/ros2-udp-mixed-shm-fastpath5-30m/`（mixed SHM 30min，camera 30.049Hz、0丢）、`validation/ros2-udp-shm-light-soak-fastpath5-30m/`（light SHM 10进程 30min，0丢）、`validation/matrix-fastpath5-final/`（14/14 PASS）、`validation/ros2-udp-fastpath/smoltcp-unit-tests.txt`（vendored smoltcp 666/666）；详见 `validation/ros2-udp-shm-rerun-30m.md`。
