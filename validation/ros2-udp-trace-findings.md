# ROS 2 UDP/SHM 异常 trace 诊断记录（2026-12-25）

本轮不重跑长时间测试；使用现有 30 分钟日志回放、`worker.cpp` 计数规则、短的 10 进程 SHM rerun 和 Linux best-effort 重跑定位问题。脚本和原始命令输出在 `validation/ros2-udp-trace/`。

## 1. SHA/SHM 10 进程：残留 Fast DDS 端口文件是间歇性清理竞态

### 观测与复现

1. 30 分钟 10 进程 SHM soak 结束后的 summary：`shm_delta=1`；当时 `/dev/shm` 有 `fastrtps_port27916`（62,656 B）。
   - **注意**：在 30 分钟 run 开始前没有记录 `/dev/shm` 的干净基线，因此不能仅凭这一条断言文件必然由该 run 创建。
2. 为了做因果验证，先 `rm -f /dev/shm/fastrtps_port*` 并确认条目数=0，然后跑 **5 秒** `--mode soak --processes 10 --transport shm --duration 5 --interval 1`：
   - 所有链路零丢包、PASS；退出后 `/dev/shm` 出现 **2 个**文件：`fastrtps_port27915`、`fastrtps_port27926`（各 62,656 B）。
   - 说明端口文件残留只需 10 进程 SHM 5 秒即可出现，不是 30 分钟累积/长测才有。
3. 清空后跑 **2 进程 IPC SHM 3 秒**：PASS，退出后 `/dev/shm` **0 个条目**。
   - 说明残留不是所有 SHM 用例都会留下，和“10 个 participant 同时退出”的路径有关。
4. Linux 的既有 IPC/mixed SHM summary 都是 `shm_delta=0`；未在 Linux 上另跑 10 进程 soak，不能直接对比。

### 重复验证：它是间歇性的，不是每次必现

在清空 `/dev/shm` 后连续做 3 次完全相同的 5 秒 10 进程 SHM soak（`--interval 1`），三次都 PASS（全部链路零丢包），退出后的条目数分别是：

| 重复 | 退出后 `/dev/shm` |
| --- | --- |
| 1 | `fastrtps_port27918`（1 个） |
| 2 | 空（0 个） |
| 3 | `fastrtps_port27926`（1 个） |

另外一次 15 秒 10 进程 SHM + LD_PRELOAD trace PASS 后 `/dev/shm` 为空。可见 10 participant 的 Fast DDS SHM 端口文件清理存在**间歇性竞态**（有时0、有时1、有时2），不是每次必留，也不是长期 leak。

### 结论

- 残留是 Fast DDS 的 SHM port 文件生命周期/清理竞态，在 StarryOS + 10 进程 SHM 退出时短跑即可间歇出现；不是 `/dev/shm` 只读或通用 SHM socket 不释放（2 进程 IPC 未见残留）。
- 当前没有把这些文件的所有者映射到具体 worker/guid；fastdds_port 编号与进程的映射需在 FastDDS 内部日志或 tracer 中确认。
- 建议：benchmark 结束后在确认无存活 worker 的前提下由 supervisor 记录并清理这次 run 新建的 `fastrtps_port*`，同时在 StarryOS/FastDDS 侧继续查 `shm_unlink`/析构顺序。不能仅把清理加在测试里掩盖根因。

原始串口：`artifacts/shm-residue-trace.txt`、`artifacts/shm-ipc-residue-trace.txt`、`artifacts/shm-residue-repeat.txt`；归档副本在 `validation/ros2-udp-trace/`。

## 1.2 新增的逐消息 `rmw_take_with_info` trace

为了验证 worker tick 推断，新增 `validation/ros2-udp-trace/rmw_take_trace.c/.so`：LD_PRELOAD 包装 `rmw_take_with_info`（dlsym RTLD_NEXT 调原函数），在取到消息后读取 `std_msgs::msg::UInt8MultiArray` 的 payload，解析 40 字节 Frame header 的 `seq`：

- 每个订阅记录 count、first_seq、last_seq、gaps、max call us；
- 若 `seq > last_seq+1` 立即打印 `RB_TAKE_GAP ns=... seq=... last_seq=... missing=...`；
- 退出时打印 `RB_TAKE_SUM` / `RB_TAKE_SUB`。

已验证在 StarryOS UDP IPC 短跑中捕获 `count=30, first_seq=1, last_seq=30, gaps=0`（`artifacts/take-trace-ipc-test2.txt`）。因此可以把 tick 计数推断落实到逐 `seq`。

## 2. SHA/SHM 10 进程：稀疏丢帧时间的 tracing

### 工具与假设

`worker.cpp` 每 250 ms 以上写一个 tick，`counts` 对每个 Stage 是 `[sent, received]`；`frame.hpp Stats.accept` 的 `gaps` 只在收到较晚 seq 时累计 `seq-last-1`。因此：

- imu 发送方 tick：`counts[0][0]=sent`；
- estimate（只接收 imu）的 tick：`counts[0][0]=sent`（每个接收再转发），`counts[0][1]=received`；
- 最终 `sent=89903, received=89872, gaps=31`：差 31 和 gaps 31 一致，说明丢的是**中间序列**，不是窗口尾部的正常截断。

用发送方 tick 的累计发送数做线性插值，计算 `D(t)=receiver_count(t)-interpolated_sender_count(t)`，再取 ±20 tick 的滑动均值。该方法是近似（tick 只有约 0.3 s，不是逐条消息 trace）；但能看到 deficit 的台阶：

| 估计时间（相对 boot，s） | 平滑 deficit 变化 | 估计丢帧 |
| --- | --- | --- |
| ~489–503 | -0.5 → -8.4 | ~8 |
| ~1689–1703 | -8.4 → -14.4 | ~6 |
| ~1830–1845 | -14.5 → -31.4 | ~17 |

脚本：`validation/ros2-udp-trace/trace_shm_gaps2.py`；输出 `shm-imu-loss-trace.txt`。端点总亏空为31，与 summary 一致。

### 与 worker tick stall 的相关性

统计 10 个 worker 的 tick 间隔（正常约300 ms，>320 ms 视为 stall）：

- 在约1831 s，多个 worker 同时出现明显长 tick：w4 estimate **586 ms**、w6 decision **593 ms**、w8 chassis **600 ms**、w5 vision **367 ms**，w0 在1837 s 有339 ms。这与最后一个最大丢帧亏空台阶（1830–1845）对齐，说明那次丢帧期间有**全局调度/执行器停顿**。
- 489–503 s 和1689–1703 s 这两个亏空台阶附近没有见到 >320 ms 的 tick；所以不能把所有31个丢失都归因于“大停顿”；也可能是更短的停顿、SHM ring 满、DDS history depth=8 的溢出或 tick 插值误差。
- 另一个明显全局 stall 在约795.8 s（w6/w7/w8/w9 等 350–400 ms），以及约1390 s（w1/w6 等 360ms），但插值亏空并没有明显台阶（可能没有丢消息，说明 stall 长度本身不一定导致丢失）。

### 下一步 trace

已按计划写出并验证 `rmw_take_trace.so`（见 §1.2），后续短 run 可以直接输出 `RB_TAKE_GAP`。但已有的 30 分钟 SHM 日志没有逐消息 trace，上面的丢失时间仍是 tick 插值估计；无法从现有日志补录精确缺失 seq。

曾尝试一次“经过 window 后暂停所有10个 robot-worker 0.6s再恢复”的因果验证脚本（`tools/tmp/pause_workers.py` + `shm-stall-trace-run2.txt`）：脚本等待/中断过程中板子串口无响应，随后由用户断电重上电恢复；该 run 没有留下可用的 trace 结果，**不能作为调度停顿导致丢帧的因果证据**。因此目前只能确认“1831s 的全局 tick stall 与那一段亏空相符”，仍不能证明全部31个 gap 的来源。

## 3. Linux UDP best_effort 29/30：第一个样本丢失

失败 sample `ipc-1M-10hz-1sub-udp-best_effort`（另一次独立 rerun 同样29/30）：

- sender (`w0`): `sent=30`, first_tx_ns=74132349103, last_tx_ns=77032346333。
- reader (`w1`): `received=29, gaps=0`, first_recv_ns=74237990434, last_recv_ns=77036628816。
- 发送周期约100 ms；`first_recv - first_tx = 105.64 ms`，而 `last_recv - last_tx = 4.28 ms`。
- `gaps=0` 且在窗口内完成29次接收意味着缺的是**首帧或末帧**（`Stats.accept` 不把缺少的头部/尾部算进 gaps）。如果是缺末帧，则首帧延迟约105ms、末帧(第29个)延迟约104ms；如果缺首帧，则第一个收到的第2帧是在其发送后约5.6ms，最后第30帧在发送后约4.3ms，两种边界只有“缺首帧”与稳态延迟一致。
- 结合 StarryOS 同样 best_effort 3 秒 case 通过 `30/30`、Linux reliable cases 通过，判断这里是 **Linux 下 best_effort 启动时首个样本没有被订阅者拿到**（FastDDS 初始匹配/预热时序），不是我们改的 UDP 路径丢包。若需 benchmark 100% 判定，应加 warm-up 丢弃前几个样本或等待 stable matching；不能静默忽略 best_effort 合法丢包。

### 用逐消息 trace 验证（已确认）

新增 `rmw_take_trace.so` 后，在 Linux 上重新跑同一 best_effort 3 秒用例，worker 的 stderr 得到：

```
RB_TAKE_SUM calls=29 taken=29 slow=2
RB_TAKE_SUB sub=... count=29 first_seq=2 last_seq=30 gaps=0 max_call_us=1950 ...
```

即 reader 明确拿到的是 **seq 2..30，共29个，没有缺中间序列**，正是缺第1帧。证据：`artifacts/linux-best-effort-trace2.txt`。

对照：
- StarryOS 同一 best_effort 用例带 tracer：`count=30 first_seq=1 last_seq=30 gaps=0`（`artifacts/take-trace-best-effort-starry.txt`）。
- Linux 同次 no-trace 重跑仍29/30（`artifacts/linux-best-effort-recheck.txt`）。
- 说明：第一次 Linux tracer run 恰逢系统刚启动，异常得到1/30、first_seq=19；随后 no-trace 恢复29/30，重跑 tracer 为29/30且首帧=2，1/30那次不作为有效样本。

结论：**Linux best_effort 的 29/30 是第一个样本未到达 subscriber，后续 seq 完整**。这与预热/匹配时序问题一致，不像是 UDP 数据路径在中间丢包。

## 4. StarryOS mixed 3 秒矩阵：内部丢帧，尚未定位到具体机制

- mixed-udp：camera sent71/recv66/gaps5；mixed-shm 88/85/gaps3（`validation/issue70-matrix-and-refined/matrix-final/.../summary.json`）。
- `gaps>0` 表示缺的是流中间的样本，不只是窗口最后没跑的帧；并且同一 mixed 用例的分离 3 秒 quick 有时 PASS，属于间歇性尾部/过载丢失。
- 3 秒 mixed-udp 的各 worker tick 间隔最大在约 250–361 ms（w2 camera 可能有360.7ms 单次），没有 30 分钟 SHM 那种 600ms 全局 stall。因此这 3 秒的 sparse loss 更像是负载瞬间的缓冲/调度抖动；现有日志不足以定位到某一层。
- 30 Hz 方面：30 分钟 refined camera worker w2 的 tick 有 **1144/6004 次间隔 >320 ms**（camera publish 阻塞 executor），而 w0/w1/w3/w4 只有 1–2 次；这与 camera `rmw_publish` 同步阻塞与调度的旧证据一致。要再逼近30 Hz，还是需要 UDP 单核热路径的减拷贝/校验或调度改造。
- refined quick 的 LD_PRELOAD probe 进一步确认：w2(camera+control) `rmw_publish n=97 total=2837.8 ms max=85.5 ms over50ms=13`，`sendto tx_calls=3872 tx_bytes=226,045,324 tx_ms=2300.9 tx_eagain=0`。即在3秒测量窗口里约2.84 s耗在 publish、sendto占2.30 s，仍是同步发送路径限制而非EAGAIN重试。

## 5. 建议的最小下一步

1. 给 worker 加可选的 `RB_GAP` 逐消息 trace（不改正式计时），用5–30秒短 run 复现并定位 SHM 丢帧是 SHM ring、FastDDS history 还是调度停顿造成。
2. 用 `fastrtps_port*` 清理验证与 FastDDS 内部日志查清10进程退出顺序；短期可在 supervisor 清理自己 run 创建的新文件，但不能当作根因修复。
3. Linux best_effort 增加 warm-up/稳定匹配阶段，或在报告中把 best_effort 的边界丢帧单列而非当作优化回归。
4. 如需继续追30Hz，优先测 loopback 的 checksum/拷贝与 poll 路径；不要再重复完整30分钟测试。

## 5.1 `683c097` 已实现的修复与验证（2026-12-25）

- **SHM 端口残留**：`bench.py` 每轮记录开跑前 `/dev/shm` 的 `fastrtps_port*` 集合，所有 worker 回收后用 `cleanup_fastrtps_ports()` 只删本轮新出现的该类文件，打印 `CLEANED_SHM` 并写入 `processes.json.cleanup.shm_removed`。连续3次5秒10进程SHM soak均 PASS，每次结束后 `/dev/shm` 为0个；串口里可见 `CLEANED_SHM fastrtps_port27928` / `...27920` 等。证据：`shm-cleanup-verify.txt`。这是 supervisor 的卫生清理，不修复 Fast DDS/OS 的竞态根因；预存文件不删。
- **best_effort 边界**：`matrix.py` 仅对 `best_effort` 用例把 `--max-loss-pct` 设为 `105/(rate*duration)`（3s×10Hz=3.5%，约允许1个启动样本）；reliable 仍严格0。`test_matrix.py` 新增断言，测试18/18 PASS。Linux 上重跑 `--sweep qos`：reliable `30/30 lost0 PASS`，best_effort `30发/29收 lost1 PASS`（matrix failures=[]，exit0）。证据：`linux-qos-sweep-postfix.txt`、`validation/ros2-udp-linux-qos-sweep/`。
- **未成功的配置尝试**（已回退，不进入代码）：把启动前 settle 从150ms增加到300/500/1000ms，仍是29/30（第一次150ms audit异常“no progress”）；`--stagger-ms 0` 更差（1/30）；`--depth 64` 仍29/30。说明这不是单纯等待匹配时间可解，worker 级预热仍需后续实现。

## 5.2 `10c14e8` tmpfs spool 解决 SHM 30 分钟 gap（2026-12-25）

- ext4 对照：4 分钟 10 进程 SHM soak 出现 350–700 ms 全局 tick 停顿并丢 1/11984；写 tmpfs的4分钟对照零丢包且无 >320 ms tick。
- 30 分钟 10 进程 SHM soak 写 `/tmp`：**PASS 全链路0丢包**（imu/estimate 89,999/89,999；其余18,000/18,000或17,999/17,999）；只有一次337ms单 worker tick，无600ms级全局停顿；`CLEANED_SHM fastrtps_port27914`。
- `bench.py --spool-dir /tmp` 先写 tmpfs、结束后复制到 `--output`；4分钟端到端最终 ext4 输出 `robot-bench verify` PASS、0丢包、tick≤308ms。Python 测试19/19。
- mixed UDP/SHM 丢帧仍未解决；详见 `ros2-udp-mixed-shm-deep-dive.md`。

## 证据与脚本

- `validation/ros2-udp-trace/trace_shm_gap.py`：原始 tick 结构，最早发现 w1/w4 counts。
- `validation/ros2-udp-trace/trace_shm_gaps2.py`：平滑 deficit 台阶。
- `validation/ros2-udp-trace/trace_udp_camera_diff.py`：mixed camera 的尝试（插值在相机发布阻塞时不准确，未用于结论）。
- `validation/ros2-udp-trace/rmw_take_trace.c` / `.so`：逐消息 take 包装器（LD_PRELOAD）。
- `validation/ros2-udp-trace/shm-residue-repeat.txt`：3次 5s SHM rerun 的残留计数（1/0/1）。
- `validation/ros2-udp-trace/take-trace-ipc-test2.txt`、`take-trace-best-effort-starry.txt`、`linux-best-effort-trace2.txt`：seq trace 结果。
- `artifacts/shm-residue-trace.txt`、`artifacts/shm-ipc-residue-trace.txt`、`artifacts/linux-best-effort-retry.txt`：短 trace 的输出。
- 主报告：`validation/ros2-udp-loopback-report.md`。
- 2026-12-25 后续：mixed/SHM 深度对照、tmpfs vs ext4 证据与未成功实验见
  `validation/ros2-udp-mixed-shm-deep-dive.md`。
