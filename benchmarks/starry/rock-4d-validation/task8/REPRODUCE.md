# ROCK 4D task8 证据复跑与核对

本文给出 #53 要求的主机侧完整流程。真实设备上的采集步骤仍按 [README.md](README.md)
的“实板对照”执行：在刚启动、尚未启用调频的空闲 ROCK 4D 上，将 `bench.c`、`opp.c`、
`guard.c` 按 README 编译，连同 `compare.sh`、`cycle.sh`、`placement.sh`、
模型和所需 RKNN 运行库放在板端目录，然后从同一次启动开始保存完整串口：

```sh
mkdir trial-01
sh compare.sh trial-01/eight
sh cycle.sh trial-01
sh placement.sh trial-01/eight
```

把 `trial-01/eight` 全部文件、其 `placement` 子目录、以及串口原始日志一起复制到
主机同一个 trial 根目录。串口日志必须放在 root 内，例如 `console.txt`；不要再从
工作目录引用另一轮的 `console.txt`。主机不需要板卡也能运行下面的检查。

## 封存与一条命令复核

在 `benchmarks/starry/rock-4d-validation/task8` 目录，先为**实际使用的**内核与运行
输入封存。`--model` / `--input` 可重复，`--dtb` / `--loader` 指向本轮实际使用的文件。
起止时间和 environment 填本轮真实值；命令只作为示例，替换尖括号内容：

```sh
python3 -B ../board_regression.py seal trial-01/eight --suite task8 \
  --commit <本轮40位提交号> --image <本轮内核镜像> --console console.txt \
  --environment board=ROCK4D --environment os=StarryOS \
  --command "sh compare.sh trial-01/eight; sh cycle.sh trial-01; sh placement.sh trial-01/eight" \
  --started-utc <ISO8601> --finished-utc <ISO8601> --result PASS \
  --model trial-01/eight/mobile.rknn --input trial-01/eight/inputs.sha256 \
  --dtb <本轮DTB> --loader <本轮加载器>
python3 -B ../board_regression.py check-task8 trial-01/eight \
  --placement trial-01/eight/placement --console console.txt
```

第二条命令只调用已有的 `check_board.py`；它会先无条件校验 `trial-01/eight/manifest.json`，
确认 `--console` 按 trial root 解析后与清单 `console_logs` 的文件和顺序一致，确认
`--placement` 目录内每个文件都已封存，再执行原有逐帧、读回和转换断言。未传
`--manifest` 也默认读取 root 下的 manifest；缺失、篡改或 suite 错误都返回非零。
`--repeat` 若提供，也必须位于 root 且已被封存。

用之前的真实实板归档（`trial-06`，提交 `1b27b8a`，内核 SHA-256
`02888b22…`）按新格式重新封存后，上述一条命令的摘要为：

```text
fixeda window_ns=[88150087849,149165568683] matched=956/956 fps=15.668 p95_ms=62.631
fixedb window_ns=[88150402506,149151443394] matched=17727/17727 fps=290.602 p95_ms=3.579
fixed common_window_ns=[88150402506,149151443394] common_duration_ns=61001040888 min_required_ns=60000000000
dynamica window_ns=[151225002334,212230826932] matched=947/947 fps=15.523 p95_ms=62.909
dynamicb window_ns=[151225555528,212226345099] matched=19137/19137 fps=313.717 p95_ms=3.524
dynamic common_window_ns=[151225555528,212226345099] common_duration_ns=61000789571 min_required_ns=60000000000
PASS fixed and dynamic readbacks, rejected settings and 30 matching recovery frames
PASS three single-core cycles with matching reference and in-run readback
same matched=840/840 start_ns=241166401128 end_ns=244427866550 elapsed_us=[2478927, 0] min_overlap_ns=0
split matched=840/840 start_ns=246569346550 end_ns=249124986292 elapsed_us=[917102, 1578572] min_overlap_ns=0
PASS 15 ordered transitions
```

逐进程窗口、共同窗口、逐帧匹配数与 15 次有向转换均由这一条命令打印；任一进程
或共同交集不足 60 秒、读回或转换顺序错误都会以非零退出。请按本轮数字核对，不
要照抄上面的历史数值。

## 故意缩短窗口的失败样例

从已封存、已通过的真实副本生成反例，不要修改原始数据。下面的步骤删掉
`fixeda.log` 最后 20 帧并同步减少 `END` 帧数，使该进程实测窗口低于 60 秒；
`manifest` 必须重新封存（否则会先被哈希校验拒绝，不能证明窗口门槛本身生效）：

```sh
cp -a trial-01/eight trial-short
python3 - <<'PY'
from pathlib import Path
p = Path("trial-short/fixeda.log")
lines = p.read_text().splitlines()
ridx = [i for i, line in enumerate(lines) if line.startswith("R ")]
drop = 20
del lines[ridx[-drop]:ridx[-1] + 1]
for i, line in enumerate(lines):
    if line.startswith("END "):
        fields = line.split()
        fields[3] = str(int(fields[3]) - drop)
        lines[i] = " ".join(fields)
p.write_text("\n".join(lines) + "\n")
PY
# 用同样的 environment/command/input 参数重新 seal trial-short，只把 --result 写成 EXPECT-REJECT；
# 然后运行同样的 check-task8 命令，预期非零退出，例如：
#   ValueError: short run fixeda
```

归档中的完整原始日志、正常检查输出和上述短窗口失败输出保存在证据分支
`evidence/pr65-issue53`（不进入本 PR 的代码 diff，链接见 PR 回复）。归档记录来自
修复前已经通过的 `trial-06`；本轮重新启动设备后的记录、manifest 和输出另存，
不使用历史数字代替新一轮实板结果。

## 板级短时 smoke

`test-suit/starryos/board-rock-4d/regression-smoke/board-rock-4d.toml` 是独立的短测
入口，运行 `cargo xtask starry test board --board rock-4d --test-case regression-smoke`
可选。默认 `smoke_seconds=10`，固定档和动态档各跑一次。它只做短时 smoke，不替代
上面的 60 秒验收，也不包含长时间压力或专项多媒体测试。
