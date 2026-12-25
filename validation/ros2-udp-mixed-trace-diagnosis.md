# mixed UDP / SHM 失败的逐消息 trace 诊断（2026-12-25）

目标：用低扰动 trace 看 mixed UDP 和 mixed SHM 到底在哪一时刻、位于发送端/接收端/中间层的哪一段失败。
本轮未改内核或业务代码；只新增了一个诊断用 LD_PRELOAD 库，仓库仍停在 `10c14e8`。

## 0. Trace 方法

`validation/ros2-udp-trace/rmw_take_gap.c/.so`：包装 `rmw_take_with_info`，在每次 `taken=true` 后读取 `std_msgs::msg::UInt8MultiArray` 的 payload 取 Frame 头里的 `seq`，按订阅维护 `last_seq`。

- 正常路径不做 `clock_gettime`，只读两个 64-bit 并比较序号，尽量不改变发送节奏；
- 只有检测到 `seq > last_seq + 1` 时打印：
  `RB_TAKE_GAP ns=<monotonic> sub=<ptr> seq=<当前seq> last_seq=<上次seq> missing=<缺几条>`
- 退出时打印每个订阅 `count/first_seq/last_seq/gaps`。

与之前 `rmw_take_trace.so` 的区别：后者每次 take 都读时钟并发多条统计，4 分钟 mixed UDP 带它跑成 0 丢包（camera 28.646 Hz），可能因多出的开销把发送率压低了约0.5%，刚好避开临界区；本轮 gap-only trace 的发送率与失败基线更接近（28.567 Hz），成功抓到了 FAIL。

两个测试均在 StarryOS（内核 `1727d36c…`，DMA/MTU/RCVBUF 为已提交状态）上，工作集 5 进程、`ROBOT_BENCH_WORKER_CPUS=0,1,2,3,4,5,6`、结果输出 `/tmp`（tmpfs，已排除 ext4 写回停顿）、`--duration 240 --ready-timeout 23 --interval 2`。

## 1. mixed UDP 失败 trace

命令：

```sh
LD_PRELOAD=/root/rmw_take_gap.so ./robot-bench --mode concurrent --workload mixed \
  --processes 5 --transport udp --duration 240 --ready-timeout 23 --interval 2 \
  --output /tmp/mixed-udp-gap-trace-4m
```

结果：**FAIL**（只 violation：`camera->vision lost 89/6856`）。

- `camera sent=6856, received=6767, gaps=89`（全部内部 gap）；`sent_hz=28.567, received_hz=28.196`，`mean_us=64302.5, p95=132351, p99=308223, max=545221`。
- 其他链路全零丢包；`decision→control received=2399/2399`，但 `mean_us=7,265,970`、`max=15,427,396`（w2 同时承担 camera 和 control，被 camera publish 阻塞，control 延迟到数秒但未丢）。
- imu→estimate：47,924/47,924；lidar→cloud 2400/2400；vision→decision6765/6765。

### 1.1 gap 发生在中段，而不是启动

窗口起点 `start_ns=4109246083338`；`RB_TAKE_GAP` 共 **60 次，missing 合计89**，时间全部落在相对窗口 **102.54–156.06 s**：

| 相对窗口时间 | 丢失条数 |
| --- | --- |
| 100–109 s | 21 |
| 130–134 s | 14 |
| 145–159 s | 34 |

没有 head/tail 缺失：`first_seq=1,last_seq=6856,count=6767`，`gaps=89`；每个 gap 行都是连续的内部 seq（例：`seq 6 last4 missing1` 等）。

### 1.2 发送端没有停、w0 没有被调度饿死、loopback 字节相等

从同一 run 的 worker tick（每~300ms）和资源采样对齐：

- w2（camera worker）的发送增量在整个期间保持约 **28–30 Hz**（每300ms约8–10帧），包括 gap 簇期间；`w2` 有142个 >320ms tick（camera publish 常态延迟），但没有 >500ms 的停顿。
- w0（vision receiver）的 tick 间隔 **全 run 没有任何 >320ms**；它的 CPU 占比稳定在 **17–19%**（w1 22%、w2 44–47%、w3 3–4%、w4 15–16%，总 CPU 约100–104%）。
- 在 gap 簇里 **w0 的接收速率本身从 ~28.7 降到 19–24 Hz**，而发送速率仍 ~28–30 Hz。
- `/proc/net/dev` lo 的 `lo_tx_bytes` 与 `lo_rx_bytes` 每秒增量在整个窗口内相等（约89–95 MB/s），没有明显少一个方向；loopback 层字节没有消失。

也就是说：发送端照常发送，接收 worker 的 CPU/定时器都没有被卡住，但 `rmw_take` 实际拿到的 camera 帧变少了 → 问题在 **FastDDS reader/订阅执行器之前的排队/投递**，不是 smoltcp 发送、不是 worker CPU 饱和、也不是全局调度停顿。

### 1.3 第一次 gap 簇伴随约 22.5 MB RSS 跳升（≈8 个 camera 帧）

| 相对时间 | RSS (KiB) | MemAvailable (KiB) | CPU (%) | 说明 |
| --- | --- | --- | --- | --- |
| 99.5 s | 113,112 | 5,871,786 | 103.5 | 稳态 |
| 101.5 s | 113,112 | 5,871,783 | 99.9 | gap 开始前最后正常采样 |
| 103.5 s | **135,616** | **5,847,206** | 107.9 | 第一次 gap 簇中 |
| 105.5 s | 135,616 | 5,847,206 | 102.9 | 之后保持 |
| 136.0 s | 135,616 | 5,847,184 | 106.4 | 第二次簇 |

- 第一次 gap 簇（~102.5–109 s）恰逢 worker 总 RSS **+22,504 KiB**、MemAvailable **−24.6 MB**；`22.5 MB ≈ 8 × 2.76 MB`（一个 camera 帧2.76MB）。
- 之后130s、145–159s 的 gap 簇没有新的 RSS 台阶，RSS 一直135,616 KiB。
- 这很像 **receiver 的 FastDDS history/缓存从稳态进入“满队列”状态**（8-deep × 2.76MB）。这也解释：w0 CPU 很低、tick 正常，但一旦 8 帧队列满，后续帧在 reader 端被丢弃/覆盖，直到 drain；收到的帧又集中补回，造成周期性的接收速率下降。

### 1.4 同期 w2 的 control 节点的 backlog 爆发

w2 同时有 camera 和 control 节点；在 t=102.4 s，w2 一个 tick 里 control sent 从927增至956（+29，正常约2–3/300ms），102.7 s 又+18。说明 w2 在 camera publish 阻塞期间积压了 control 回调，解除阻塞时批量处理；`decision→control` 的平均 7.3 s 延迟由此而来。它没有导致 control 丢包，但说明 **w2 确实是负载瓶颈**。

### 1.5 仍不能确定的一点

traced 的4分钟 run 里 w0 的 CPU/idle 都没显示它“忙不过来”；缺失集中在 DDS reader 侧。要区分：
1. FastDDS **reader history depth=8 溢出**（最吻合 RSS+8帧），还是
2. w2 的 `create_wall_timer` 在恢复阻塞后产生 **burst 发布** 使读者队列瞬间溢出，还是
3. FastDDS/executor 的接收唤醒/消费节拍问题；

还缺一项：**camera `rmw_publish` 的逐次时间戳和 `rmw_take` 的单帧耗时/排队耗时**。目前 `--depth 64` 全节点加深反而更差（丢316/6294、延迟>16s），`RCVBUF 8MiB` 也更差（丢74/6916），说明“简单加大队列”不能解决；需要分别测量 reader/writer depth，或让 camera burst 平滑化。

## 2. mixed SHM 失败 trace

命令同上换 `--transport shm`，输出 `/tmp/mixed-shm-gap-trace-4m`。

结果：**FAIL**，仅 `camera->vision lost 5/7198`。

- 4 次 `RB_TAKE_GAP`，共缺5条，全部发生在窗口后 **0.777–0.808 s**：
  - `t=0.777 s seq=6 last4 missing1`（缺 seq5）
  - `t=0.790 s seq=10 last7 missing2`（缺 seq8,9）
  - `t=0.799 s seq=13 last11 missing1`（缺 seq12）
  - `t=0.808 s seq=15 last13 missing1`（缺 seq14）
- 之后 **239.2 s 没有任何 gap**；最终 `camera sent=7198, received=7193, sent_hz=29.992, received_hz=29.971`，`mean_us=11,548, p95=11,855, max=572,735`（大的 max 是启动时）。
- 其他链路全部 0 丢包；`decision→control` mean仅 **2.4 ms**（UDP 是数秒），SHM 整体负载低很多。

### 2.1 启动首秒 receiver 只处理了4帧

早期 tick（相对窗口）：

| 相对时间 | w2 camera sent | w0 vision received |
| --- | --- | --- |
| 0.18–0.19 s | 4 | 0 |
| 0.44 s | — | 4 |
| 0.51 s | 13 | — |
| 0.70 s | — | 4 |
| 0.77 s | 21 | — |
| 0.99 s | — | 23 |
| 1.02 s | 29 | — |

- w2 从 t≈0 就立即按约30Hz发送；
- w0 在 0.44 s 首次收到4帧后，到0.99 s 才从4追到23；这0.55s 里正好丢了5帧（seq5、8、9、12、14）；
- 之后 w0 稳定30Hz，0丢包到240s。
- 资源：启动时 RSS 从162,040 KiB（-0.4s）涨到239,364 KiB（1.65s，**+77 MB**），随后稳定在239,5xx；`shm_count=43` 从启动到结束不变。这像 SHM 大消息/segment 首次映射、页分配、cache 冷启动。
- 结论：**mixed SHM 的稀疏丢帧是启动瞬态**，不是稳态吞吐问题。用 warm-up（丢弃首秒/预热 SHM 缓冲）预期可完全避免；目前 benchmark 和 worker 没有 warm-up，所以每次 mixed-shm 在窗口首秒可能丢几条。

## 3. 对比总结

| 项目 | mixed UDP | mixed SHM |
| --- | --- | --- |
| 失去位置 | 稳态中段 102.5–156.1s（3簇） | 窗口启动后 0.777–0.808s（仅首秒） |
| 丢失量 | 89/6856（1.30%） | 5/7198（0.069%） |
| 发送端 | 28–30 Hz 一直发送 | 30 Hz 立即发送 |
| 接收 worker tick | 全部正常（无>320ms） | 启动时处理慢，随后正常 |
| 接收 CPU | ~17–19% 稳定 | 启动时初始化；稳态正常 |
| 特殊迹象 | 第一次 gap 时 RSS +22.5MB≈8帧；w2 control backlog | 启动 RSS +77MB；首0.55s只处理4帧 |
| 归因 | FastDDS receiver/history/队列（depth8 满）最吻合；具体触发待 publish burst/单帧耗时 trace | 启动冷缓冲/SHM 初始化瞬态 |
| 稳态表现 | `decision→control` 延迟数秒，但 camera 才丢 | 29.99Hz、mean11.5ms、0丢包 |

## 4. 建议的下一步

1. **mixed SHM**：加 warm-up（窗口前预热或丢弃首1s），然后用 4min/30min 验证即可；不改协议路径预计能消除 startup 5 gap。
2. **mixed UDP**：加两类低开销 trace：
   - wrap `rmw_publish`，记录 camera 各次发布的时间戳（检测 burst 间隔）与 publish 耗时；
   - wrap `rmw_take_with_info`，记录每帧从进入等待到拿到消息的排队时间、以及回调/take 耗时。
   重点确认是否为“w2 阻塞后 burst → w0 depth8 queue 溢出”；若是，优先做 reader depth 单独加大或 camera burst 平滑，而不是全节点 depth64（已证更差）。
3. 当前证据已排除：全局 tick stall、w0 CPU 饱和、smoltcp 发送停止、loopback 字节丢；不要再用加大全局 depth/RCVBUF/绑核来修 mixed。

## 5. 原始证据

- `validation/ros2-udp-mixed-gap-trace/mixed-udp-gap-trace-4m/`：UDP 4min trace 完整结果（`w0-g0.log` 含60条 `RB_TAKE_GAP`，`w2-g0.log` 含 early/slow tick，`resources.jsonl`）。
- `validation/ros2-udp-mixed-shm-gap-trace/mixed-shm-gap-trace-4m/`：SHM 4min trace 完整结果（`w0-g0.log` 含4条 gap）。
- `artifacts/mixed-udp-gap-trace-4m.txt`、`artifacts/mixed-shm-gap-trace-4m.txt`：串口输出（summary、gaps、subs）。
- `artifacts/mixed-udp-gap-trace-analysis.txt`：gap 时间排序、5s 分桶、w0/w2 tick 对齐、资源前45s。
- `validation/ros2-udp-trace/rmw_take_gap.c/.so`：本轮低开销 gap tracer 源码/二进制（`analyze_mixed_gap_trace.py` 也在同目录）。
- `artifacts/mixed-udp-trace-4m.txt`：带旧 `rmw_take_trace.so` 的4分钟对照（PASS，0丢，camera28.646Hz；表明小幅速率差异可改变临界结果）。
- 相关背景：`validation/ros2-udp-mixed-shm-deep-dive.md`。

## 6. 后续修复与验证（`50abd30`）

提交 `50abd30 bench: fix mixed SHM startup drops and UDP history overflow` 已按上述诊断修复：

1. **mixed SHM**：`workload.py` SHM `segment_size` 16→64 MiB。4分钟 mixed SHM 从丢5/7198变为 `7199/7199`、gaps0、sent_hz29.996；3次3秒 SHM 从曾丢3变为 `89/89、89/89、90/90` 全 PASS。
2. **mixed UDP**：publish 时间戳 trace 证实 **无 burst**（最小 publish 起点间隔26.07ms，无<25ms；long>50ms有少量但最大83.87ms）；RSS+22.5MB只发生 w0，说明是 reader history。w0-only depth32仍丢52/6828；camera writer(w2)+vision reader(w0)=32 两次4min均 PASS（6829/6829、6805/6805）；全节点depth32的4min也 PASS `6916/6916`。因此 `bench.py` 中 mixed 默认 depth32（显式 `--depth` 可覆盖；其他模式默认8），`matrix._mixed` 使用32。
3. 最终 `matrix.py --sweep mixed --duration 3`（不设 worker affinity）：**mixed-udp PASS、mixed-shm PASS、failures=[]、exit0**。Python 测试21/21。
4. 限制：修复后的30分钟 mixed 长测未重跑；30Hz 仍未达到（mixed UDP camera约28.4–28.8Hz，mixed SHM≈30Hz）。
5. 结果归档：`validation/ros2-udp-mixed-fixed/`，tar `artifacts/mixed-fixed-evidence.tgz`。
