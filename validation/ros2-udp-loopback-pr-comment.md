# PR #72 待审评论（未发布）

## 补充验证：Linux 最终矩阵与 split20 stress 已补齐

在 `a7ec808` 的 CI 全绿之后，又补做了此前 PR 正文中列为“未覆盖”的两项验证，并修复了 20 进程 stress。

### 1. Linux 最终 gated 完整矩阵

- 使用最终 gated worker（`09fab3d0…`），不设 `ROBOT_BENCH_WORKER_CPUS`，strict 0 丢包，完整 14 例：
  `./matrix.py --output /tmp/linux-final2-matrix --duration 3 --ready-timeout 23 --timeout 90 --allow-failures`
- 结果：**14/14 PASS，failures=0**，含 `best_effort`、mixed-udp、mixed-shm。
- 此前“Linux 14/14 是 warmup-all 变体、最终 gated 版未跑完整矩阵”的遗留已关闭。

### 2. Starry `smoke.sh --stress` / split20 修复（追加提交 `897c77b`）

根因与修复：

- 20 participant 下默认 `--stagger-ms 150` 会造成 discovery 超时；`--stagger-ms 1000` 可稳定 `WINDOW 0 ready=20`。
- worker 写出最终 `end` 后，`run()` 返回析构 executor/stages 时，Fast DDS teardown 在 20 participant 下阻塞（`rclcpp::shutdown()` 300s 不返回）。StarryOS 改为在 main 线程写完 `end` 后直接 `_exit(status)`；Linux 保留正常 `rclcpp::shutdown()` 路径。
- fast-exit 会留下 Fast DDS SHM 文件；supervisor 现在按本轮快照清理所有新建的 `fastrtps_*` 段与 `sem.fastrtps_*` 信号量（此前只清 `fastrtps_port*`）。
- `smoke.sh`：split20 使用 `--depth 32 --stagger-ms 1000 --ready-timeout 180 --stop-timeout 60`；soak10 使用 `--stop-timeout 60`；README 同步更新；新增 SHM 清理单测。

最终结果（干净 SD，fastpath6 `b465f0ea…`；worker `09fab3d0…`；bench `94d51fed…`；matrix `3ed24ba7…`；smoke `3d7cc268…`）：

| 测试 | 结果 |
|---|---|
| `./smoke.sh --stress`（默认 9 例 + mixed-udp + soak10 + recovery10 + split20） | **13/13 PASS**，exit0，`SHM after=0`，无残留 worker |
| Starry 完整 matrix（14 例，strict 0 丢包） | **14/14 PASS**，`failures=0`，`SHM after=0` |
| Linux 最终 gated 完整 matrix（14 例） | **14/14 PASS**，`failures=0` |
| robot-bench Python | **22/22 PASS**（WSL；板端 Python 缺 `pyexpat`，21/22 + 1 环境 error） |

此外补跑了 `split11` PASS。完整记录：`validation/ros2-udp-starry-final/`、`validation/ros2-udp-linux-final2/`、`validation/ros2-udp-loopback-report.md` §16.6。

**仍属未覆盖**：真实 Ethernet 对端回归、mixed camera timer 30.05 Hz 验收口径等（见 PR 正文“已知风险”）。`897c77b` push 后会触发新一轮 CI。
