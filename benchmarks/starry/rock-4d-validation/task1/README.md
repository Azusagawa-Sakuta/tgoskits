# ROCK 4D GNU tar 目录权限

在 ROCK 4D 上用 GNU tar 1.34 解包 `modes.tar`，`outer` 的权限停在 0700，`outer/inner` 未创建，命令返回 2。Linux 对照中，创建外层目录后可用 `openat2` 打开它，板端原实现返回 `EOPNOTSUPP`，后续恢复目录权限也失败。

## 1. 验证结果

实测使用 RK3576 上的 ChenlongOS。以下记录采自当时的板端环境，离线程序只读取归档文件。

### 1.1 实测记录

修复后返回 0，外层 0750、内层 0700，与 Linux 对照一致。

### 1.2 离线复核

进入本目录执行 `python3 -B verify.py`，可核对[早期解包数据](receipts.txt)、[首次审阅回归](review.txt)和[组合内核复测](live15.txt)。原始记录保留 tar 的退出码和目录模式。`probe.c` 另行覆盖 `fchmodat2`，不能单独证明解包成功。

## 2. 实板复现

按目录范围解析 `openat2` 的路径，恢复通过固定描述符修改原对象权限的行为，并验证独占创建遇到已有路径的错误返回。保留所有者和路径范围检查。

### 2.1 环境准备

主机在本目录交叉编译 `aarch64-linux-gnu-gcc -O2 -Wall -Wextra -Werror probe.c -o probe`，将产物传到独立的板端测试目录。如要追踪系统调用，另用 `aarch64-linux-gnu-gcc -O2 -fPIC -shared tar-trace.c -ldl -o tar-trace.so` 编译跟踪库。`mke2fs.conf` 供主机 ext4 扩容回归使用，主机还需要 e2fsprogs 和 sfdisk。

### 2.2 操作步骤

在空目录生成保留内外目录权限差异的样本。

```sh
mkdir -p outer/inner
chmod 0750 outer
chmod 0700 outer/inner
tar -cf modes.tar outer
```

将归档传到板端另一个空的可写 ext4 目录，运行 `tar -xpf modes.tar` 后立即记录 `echo $?`，再执行 `stat -c '%a %n' outer outer/inner`。使用 GNU tar 1.34 对照 Linux。单独执行 `./probe` 检查固定描述符改权限和拒绝跟随符号链接的行为。

## 3. 2026-12-15 审阅回归

同一份 C 测试先在 Linux x86_64 下运行，再静态交叉编译为 AArch64 程序，在 ROCK 4D 的原卡默认内核与内存试启动内核各执行一次。[对照记录](review.txt)保留测试输出、板端返回码和 SHA-256。逐行比较两个成功环境的 `PASS` 断言，任何一行缺失都会使 `verify.py` 退出失败。

### 3.1 创建竞争和路径解析

[openat2 用例](../../../../test-suit/starryos/qemu/system/bugfix-nix-openat2-resolve/src/main.c)用双向管道让父子进程同时创建文件。每轮核对两个打开对象和目录项的设备号及 inode，删除文件后再开始下一轮。旧内核第 1 轮子进程得到 `EEXIST`。修复后 12 轮全部一致，`O_EXCL` 仍拒绝已有文件和链接。用例能复现竞争，具体交错取决于调度。

当工作目录和 dirfd 都在 procfs 上时，`RESOLVE_NO_XDEV` 打开绝对路径 `/` 从进程根开始，成功。相对路径 `..` 确实离开 procfs，返回 `EXDEV`。保留 `BENEATH`、`IN_ROOT` 和中间链接的范围检查。

### 3.2 文件描述符和普通目录

[描述符用例](../../../../test-suit/starryos/qemu/system/bugfix-bug-open-path-fchmod-bypass/src/main.c)在独立子进程里切换根目录并建立普通的 `/dev/fd/3`，确认按普通路径重新打开、改权时只改变该文件。真实 procfs 链接和对应的 `/dev/fd/3` 别名仍能定位已删除的原 inode。非规范编号 `+3` 和 `03` 经 `openat`、`readlinkat`、`fchmodat` 和 `execve` 均得到 `ENOENT`。

### 3.3 复现方式

在仓库根目录以下列命令构建。Linux 对照执行描述符用例需要能在子进程中执行 `chroot`。先确认 `/proc` 和 `/dev/fd` 可用，并从没有继承多余文件描述符的终端运行。将两份 AArch64 程序和本目录的 `probe.c` 编译产物传到板端，依次执行并保留退出码。

```sh
cases=test-suit/starryos/qemu/system
for case in bugfix-nix-openat2-resolve bugfix-bug-open-path-fchmod-bypass
do
    gcc -Wall -Wextra -Werror -O2 "$cases/$case/src/main.c" -o "/tmp/$case"
    "/tmp/$case" || exit 1
    aarch64-linux-gnu-gcc -Wall -Wextra -Werror -O2 -static \
        "$cases/$case/src/main.c" -o "/tmp/$case.arm64"
done
```

本次内存试启动基于 `3b41ef2ee` 加本次文件系统修正，同时包含独立的 TCP 预验改动及上游 #41 的候选代码。默认启动文件未改。使用同一个 `modes.tar` 重新解包，GNU tar 1.34 返回 0，外层 0750、内层 0700。板上时钟早于归档时间，出现两条文件时间在未来的提示。记录仅摘取版本、退出码和权限，未验证时间戳还原。

### 3.4 组合内核复测

2026-12-15 在同一块 ROCK 4D 上用 `live15.bin` 再次试启动。文件系统修正来自 `853804bd4`，本地测试快照为 `bf69c9c04d816bcbca5acb6dece8cde38bb12788`，源码树为 `19a5302ef23d701827d9319345922b98763c6025`。该快照同时包含 TCP 修正及 #9、#11、#41、#43、#45 的候选代码，仅用于本地组合验证，未合入远端集成分支。[复测记录](live15.txt)列出候选提交、构建参数、镜像和日志摘要。

使用 `cargo xtask starry build --preset rock-4d` 构建 AArch64 八核镜像，release 优化级别为 1，关闭 LTO。U-Boot 从 `mmc 1:3` 的 ext4 测试目录加载 12,619,776 字节，内存 CRC32 为 `5d031b11`，与构建产物一致。Linux 和默认内核沿用第 3 节的对照数据，四段 `trial` 输出采自这次启动。串口时间取各段内核消息的首尾时间，不作为用时统计。

`open1` 的 12 轮并发创建、独占创建和挂载边界检查全部通过，`fd1` 的真实链接、同名普通文件与非规范编号断言均与 Linux 一致。`probe1` 报告 `EXTRA_ABI_FAILURES=0`。在新建的 ext4 临时目录中用 GNU tar 1.34 解包同一份 `modes.tar`，返回 0，`outer` 为 0750，`outer/inner` 为 0700。两条归档时间超前的提示保存在记录中，本次只核对返回码和目录权限。
