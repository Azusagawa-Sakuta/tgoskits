# 最终 fastpath5 上的 mixed SHM / light SHM soak 与 smoltcp 单测（2026-12-25）

环境：提交 `64d6247` 对应内核 `dcb6945ca28001d9b7799c4feb77d074f55a6c4e13818570a55c72aefb4b1db0`，workload camera timer 30.05Hz，`--spool-dir /tmp`；板端状态/输出目录已确认干净。

## 1. mixed SHM 30 分钟

命令：
```
cd /root/robot-bench-run
export ROBOT_ROS_PREFIX=/opt/ros2-loopback
export ROBOT_BENCH_WORKER_CPUS=0,1,2,3,4,5,6
./robot-bench --mode concurrent --workload mixed --processes 5 --transport shm --qos reliable \
  --duration 1800 --ready-timeout 23 --interval 2 --spool-dir /tmp \
  --output /root/issue70-runs/mixed-shm-fastpath5-30m
```

结果：**PASS；`robot-bench verify`=0；violations=[]；全部9条链路 lost=0、gaps=0。**

| 链路 | sent/received | Hz | mean/p95 | 备注 |
| --- | ---: | ---: | ---: | --- |
| camera→vision | 54089/54089 | **30.049** | 11.11 / 12.90ms | 0丢；p99 39.74ms、max270.8ms |
| imu→estimate | 357510/357510 | 198.617 | 0.73 / 0.77ms | 0丢 |
| lidar→cloud | 18000/18000 | 10.000 | 4.73 / 5.58ms | 0丢 |
| decision→control | 17998/17998 | 9.999 | 2.29ms | 0丢 |
| control→chassis | 17998/17998 | 9.999 | 0.63ms | 0丢 |
| chassis→feedback | 17998/17998 | 9.999 | 1.04ms | 0丢 |

- worker CPU 70.7%；RSS `478,584→479,912 KiB`（+1.3MB 后平稳），`shm_count` **43 恒定**，threads **45**、fds **36**、sockets0 全程不变。
- 输出归档：`validation/ros2-udp-mixed-shm-fastpath5-30m/`。

## 2. light SHM soak（10 进程）30 分钟

命令：
```
unset ROBOT_BENCH_WORKER_CPUS
./robot-bench --mode soak --processes 10 --transport shm --duration 1800 \
  --ready-timeout 30 --interval 2 --spool-dir /tmp \
  --output /root/issue70-runs/shm-light-soak-fastpath5-30m
```

结果：**PASS；`verify`=0；violations=[]；workers=10、reaped=10；全部9条链路 lost=0、gaps=0。**

- camera `18000/18000`（10.000Hz）；decision→control `17999/17999`（9.999Hz）；其余链路同样0丢（完整 edge 数据见 summary）。
- worker CPU 14.7%；RSS `814,540→816,284 KiB`（+1.7MB 后平稳）；`shm_count` **83 恒定**；threads **90**、fds **71**、sockets0 全程不变。
- 输出归档：`validation/ros2-udp-shm-light-soak-fastpath5-30m/`。

## 3. vendored smoltcp 自带单测

首次离线失败于缺少 dev-deps（`insta` 等）；通过 `127.0.0.1:7897` 代理联网解析后运行：

```
cd /root/tgoskits
export http_proxy=http://127.0.0.1:7897 https_proxy=http://127.0.0.1:7897
export HTTP_PROXY=http://127.0.0.1:7897 HTTPS_PROXY=http://127.0.0.1:7897
CARGO_NET_GIT_FETCH_WITH_CLI=true cargo test --manifest-path net/ax-net/vendor/smoltcp/Cargo.toml --lib
```

结果：**`666 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`**（default features，0.24s）。
新增 unit test **`socket::udp::test::test_loopback_enqueue_with_respects_metadata_and_capacity`** 单独运行通过（1 passed; 665 filtered out）。
完整输出：`validation/ros2-udp-fastpath/smoltcp-unit-tests.txt`。
- 测试产生的 `net/ax-net/vendor/smoltcp/target/` 已被 `.gitignore` 忽略；`git status --short` 保持干净；未产生需提交的源码变化。

## 4. 结论

- 最终 fastpath5 内核上，**mixed SHM 30min** 与 **light SHM 10进程 30min** 均 PASS、全链路0丢、无 fd/thread/shm 泄漏，RSS 平稳。
- **vendored smoltcp 666/666 单测 PASS**。
- 30min mixed SHM camera 30.049Hz；30min mixed UDP camera 30.041Hz（见 `ros2-udp-fastpath-30hz.md`）；14例矩阵14/14 PASS。
- 原始日志：`artifacts/shm-rerun-30m-both.txt`、`artifacts/verify-shm-reruns.txt`；合并归档 `artifacts/shm-rerun-evidence.tgz`。
