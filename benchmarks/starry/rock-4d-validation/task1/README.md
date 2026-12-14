# ROCK 4D GNU tar 目录权限

在 ROCK 4D 上用 GNU tar 1.34 解包 `modes.tar`，`outer` 的权限停在 0700，`outer/inner` 未创建，命令返回 2。Linux 对照中，创建外层目录后可用 `openat2` 打开它，板端原实现返回 `EOPNOTSUPP`，后续恢复目录权限也失败。

## 1. 验证结果

实测使用 RK3576 上的 ChenlongOS。以下记录采自当时的板端环境，离线程序只读取归档文件。

### 1.1 实测记录

修复后返回 0，外层 0750、内层 0700，与 Linux 对照一致。

### 1.2 离线复核

进入本目录执行 `python3 -B verify.py`，可核对[实测数据](receipts.txt)。原始记录保留 tar 的退出码和目录模式。`probe.c` 另行覆盖 `fchmodat2`，不能单独证明解包成功。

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
