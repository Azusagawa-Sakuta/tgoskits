# 30 Hz 优化尝试与结论（2026-12-25）

目标：在 `50abd30` 修复 mixed 稀疏丢帧后，把 mixed UDP 的 camera 从 `28.4–28.8 Hz` 推到 30 Hz；达到短测 30 Hz 后再跑长测。

**本文件记录的是第一轮未成功的尝试**：实验性 checksum offload/vendor 补丁、camera rate32、10进程、camera 单独 worker、无亲和性、maxMessageSize 等均未突破 ~28.4–28.8 Hz 的上限，已全部回退。

**后续已由 `64d6247` 的 localhost UDP 直投 fast path 解决**：短测30.033Hz、30min 30.041Hz、0丢、矩阵14/14 PASS；见 `ros2-udp-fastpath-30hz.md` 与主报告 §14。

## 1. 起点（50abd30 后）

- mixed SHM：已约 30 Hz（4min `7199/7199`, `29.996Hz`）。
- mixed UDP：4min `6916/6916`, `28.817Hz`；60s 基线 `1700/60=28.333Hz`。
- w2 camera worker CPU ~45%；worker 总 CPU ~103%（约1核）；loopback 字节约94MB/s。
- `rmw_probe` 旧数据：w2 `rmw_publish` 占总时间约 90%+，`sendto tx_eagain=0`；说明同步发送路径是时间主项。

## 2. 实验 1：loopback-only UDP checksum offload

判断：loopback 不需要 UDP checksum；此前临时让所有 checksum 忽略的上限实验有约 +8% 的迹象。

实现：
- 将 smoltcp 2f4d2a0 vendor 到 `net/ax-net/vendor/smoltcp` 并改 Cargo patch。
- 只对 IPv4 源/目的均为 `127/8` 的 UDP 设置 `Checksum::None`：
  - `iface/interface/mod.rs::dispatch_ip`：TX `caps.checksum.udp=None`，并让 IP header emit 使用该 caps；
  - `iface/interface/udp.rs::process_udp`：RX `checksum_caps.udp=None`。
  - IPv4 header、TCP、ICMP、IPv6、非 loopback 流量全部保持原 checksum 语义。
- host `cargo test -p ax-net --features host-test --lib`：**178/178 PASS**（含 raw UDP checksum、loopback TCP、物理 offload 测试）。
- 构建候选内核 `artifacts/ros2-udp-loopback-loopback-csum-warn-starryos.bin`，SHA-256 `0e20ea0b2c0c14d52de8e3fdab47f0df38685daf59f979c81f5d897125dc4b05`。

结果（同命令 60s，worker CPU0–6）：
- 旧内核：camera `1700/60 = 28.333 Hz`，mean latency 49.1ms、p95 77.3ms；
- csum 内核：camera `1704/60 = 28.400 Hz`，mean latency 44.5ms、p95 64.5ms；
- 丢包 0，PASS。
- 3 次 3 秒短测：74/73/68 帧（短测启动波动大；matrix 3s 原本也只有 41/90，不能用3秒判吞吐）。
- 30 秒 `rmw_probe`（csum kernel）：w2 publish n=1147 total 27402ms/30000ms, max76.5ms, over50ms37次；`tx_calls49484`。probe 本身有开销，占比只作定性。

**结论：checksum offload 只略微降低延迟（49→44.5ms），吞吐 28.33→28.40Hz 几乎不变。它不是 30Hz 的主要瓶颈，而且 vendor smoltcp 改动大、收益不足；已完整回退。**

## 3. 实验 2：camera timer 目标 32Hz

为区分"timer/missed deadline" vs "吞吐硬上限"：
- 把 workload camera rate 从30改32（其余相同），30s run：camera `854/30=28.467 Hz`，`target_hz=32`。
- **实际发布仍停在28.47Hz** —— 不是 timer 固定损耗，而是发布路径吞吐上限。
- 已回退 workload（恢复30）。

## 4. 实验 3：进程/拓扑/亲和性

| 试验（60s，除非注明） | camera 实际 | 结果 |
| --- | --- | --- |
| 基线 5进程，worker CPU0–6 | 28.333 Hz | PASS 0丢 |
| 10进程（camera 独占） | **25.967 Hz** | PASS 0丢，但更慢（更多 DDS/worker 线程开销） |
| camera 单独 worker + control 移到 w4（仍5进程） | **28.167 Hz** | PASS 0丢；**decision→control mean 3.3ms（原 ~1.4s）** |
| 不设 `ROBOT_BENCH_WORKER_CPUS`（全CPU） | **27.967 Hz** | PASS 0丢，更慢 |

- **把 control 从 camera worker 移走能极大改善 control 延迟（1.4s→3.3ms），但 camera 吞吐不升反略降（28.17）；不是30Hz解。**
- 10进程和取消绑核都更差；无新优化提交。

## 5. 实验 4：maxMessageSize 65000→65400

- 60s：camera `1708/60=28.467Hz`、0丢、PASS。
- 与65000相同，没有突破；已回退。

## 6. 无法测 CPU7 / protocol executor

- `/proc/stat` 的 `cpuN` 行在 Starry 上彼此相同（是聚合值镜像），不能得到 CPU7 利用率。
- `/proc/*/comm` 没有 `net-protocol` 线程，无法从用户态读它的 `/proc/<tid>/stat`。
- 全局 `/proc/stat` 与 worker `cpu_ticks` 的统计口径不一致，无法可靠归因；未据此下结论。

## 7. 本次尝试的结论

- 30Hz 缺的是约 **1.2–1.6Hz（4–5.5%）实际发布吞吐**；现状是**硬上限 ~28.4–28.8Hz**，不是 timer 目标、不是 checksum、不是 control 共置、不是 depth/RCVBUF、不是 CPU 数量。
- 可能的下一步（本轮未做/未证实）：
  1. 给 `net-protocol` 执行器/worker 加内核级 per-thread CPU 采样（或 perf 类工具），确认是 protocol executor 单线程还是 w2 的 submit path；
  2. 降低单帧数据路径成本：43个 UDP datagram 的 sendto/copy/唤醒；批量发送、零拷贝/环缓冲复用、降低每 datagram 的锁/唤醒开销；
  3. 研究异步发布/发送侧排队（当前 SYNCHRONOUS），或为 camera 使用独立 writer/线程；需要调整 benchmark 计时语义；
  4. 降低 worker 侧 2.76MB 的 `fill()`/`valid()` 成本（目前每帧全量写/校验）；但这是 benchmark 自身开销，需保持校验语义。
- **没有达到30Hz，因此没有跑长测**。实验内核、vendor smoltcp、rate32、isolate/maxmsg workload 均已回退；板端 `/boot/starryos.bin` 恢复 `1727d36c…`，board bench/workload/matrix 与 `50abd30` 一致，`/dev/shm` 为0。

## 8. 证据

- 60s csum：`validation/ros2-udp-trace/mixed-udp-csum-60s.txt`；基线：`mixed-udp-cpu7-60s.txt`。
- csum 短测/探针：`mixed-udp-csum-quick3.txt`、`mixed-udp-csum-probe30s.txt`。
- rate32：`mixed-udp-csum-rate32-30s.txt`。
- 10proc：`mixed-udp-10proc-csum-60s.txt`。
- isolate：`mixed-udp-isolate-csum-60s.txt`。
- no affinity：`mixed-udp-csum-noaffinity-60s.txt`。
- maxmsg：`mixed-udp-csum-maxmsg-60s.txt`。
- csum 内核：`artifacts/ros2-udp-loopback-loopback-csum-warn-starryos.bin`（未采用）。
- 相关主报告：`validation/ros2-udp-loopback-report.md` §12/§13。
