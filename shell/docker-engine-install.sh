#!/bin/sh
# Docker + Compose 离线安装脚本。
#
# 用法: sh docker-engine-install.sh [离线目录]
#
# 离线目录中需要包含 docker-<版本>.tgz（Docker 官方静态二进制包）以及可选的
# docker-compose 单文件。脚本兼容 systemd 与非 systemd 发行版，并在 SELinux、
# cgroup、iptables 缺失等国产 Linux 常见环境中给出可用的默认配置。
set -eu

# SSH 非登录 shell 的 PATH 往往缺少 /usr/sbin，国产系统上会把 modprobe、sysctl、
# restorecon、usermod 等误判为缺失。
PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:$PATH
export PATH

ENGINE_DIR=${ENGINE_DIR:-${1:-}}
if [ -z "$ENGINE_DIR" ]; then
  ENGINE_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
fi
ENGINE_DIR=${ENGINE_DIR%/}

step() {
  printf 'STEP|%s|%s|%s\n' "$1" "$2" "$3"
}

fail() {
  step "$1" "failed" "$2"
  exit "${3:-1}"
}

TMP=
cleanup() {
  if [ -n "$TMP" ]; then
    rm -rf "$TMP"
  fi
  if [ -n "${SUDO_PASS_FILE:-}" ]; then
    rm -f "$SUDO_PASS_FILE"
  fi
  return 0
}
trap cleanup EXIT INT TERM HUP

[ -d "$ENGINE_DIR" ] || fail 0 "未找到离线安装目录: $ENGINE_DIR。请改用一键安装，或先把离线包上传到该目录" 3

# 兼容调用方传入介质根目录、实际内容在 docker-engine 子目录的情况。
if ! ls "$ENGINE_DIR"/docker-*.tgz >/dev/null 2>&1 && [ ! -d "$ENGINE_DIR/docker" ] \
  && [ ! -f "$ENGINE_DIR/dockerd" ] && [ -d "$ENGINE_DIR/docker-engine" ]; then
  ENGINE_DIR=$ENGINE_DIR/docker-engine
fi

SUDO=
SUDO_MODE=
if [ "$(id -u)" -eq 0 ]; then
  SUDO_MODE=root
elif command -v sudo >/dev/null 2>&1 && sudo -n true >/dev/null 2>&1; then
  SUDO="sudo -n"
  SUDO_MODE=nopass
elif [ -n "${SUDO_PASS_FILE:-}" ] && [ -f "$SUDO_PASS_FILE" ] && command -v sudo >/dev/null 2>&1; then
  if sudo -S -p '' -v < "$SUDO_PASS_FILE" >/dev/null 2>&1; then
    SUDO="sudo -n"
    SUDO_MODE=passfile
  else
    rm -f "$SUDO_PASS_FILE"
    fail 0 "sudo 密码校验失败，请确认当前用户的登录密码正确且具备 sudo 权限" 4
  fi
else
  fail 0 "安装 Docker 需要 root 权限、免密 sudo，或在安装时提供当前用户的 sudo 密码" 4
fi

as_root() {
  case "$SUDO_MODE" in
    root)
      "$@"
      ;;
    nopass)
      sudo -n "$@"
      ;;
    passfile)
      if sudo -n true >/dev/null 2>&1; then
        sudo -n "$@"
      elif [ "${1:-}" = "tee" ]; then
        sudo -S -p '' -v < "$SUDO_PASS_FILE" >/dev/null 2>&1
        sudo -n "$@"
      else
        sudo -S -p '' "$@" < "$SUDO_PASS_FILE"
      fi
      ;;
  esac
}

# 1. 定位 Docker 静态二进制包。
TGZ=
for candidate in "$ENGINE_DIR"/docker-*.tgz "$ENGINE_DIR"/docker-*.tar.gz; do
  if [ -f "$candidate" ]; then
    TGZ=$candidate
    break
  fi
done

if [ -n "$TGZ" ]; then
  command -v tar >/dev/null 2>&1 || fail 1 "目标主机缺少 tar 命令，无法解压安装包" 5
  TMP=$(mktemp -d 2>/dev/null || mktemp -d -t docker-engine)
  tar -xzf "$TGZ" -C "$TMP" || fail 1 "解压 Docker 安装包失败" 5
  if [ -d "$TMP/docker" ]; then
    SRC=$TMP/docker
  else
    SRC=$TMP
  fi
elif [ -d "$ENGINE_DIR/docker" ]; then
  SRC=$ENGINE_DIR/docker
elif [ -f "$ENGINE_DIR/dockerd" ]; then
  SRC=$ENGINE_DIR
else
  fail 1 "离线目录中缺少 docker-*.tgz 或已解压的 dockerd" 5
fi

[ -f "$SRC/dockerd" ] || fail 1 "Docker 安装包中缺少 dockerd" 5
[ -f "$SRC/docker" ] || fail 1 "Docker 安装包中缺少 docker 客户端" 5
step 1 success "已找到 Docker 静态二进制包"

# 2. 架构校验，避免把 AMD64 包装进 ARM 主机。
HOST_ARCH=$(uname -m 2>/dev/null || echo unknown)
case "$HOST_ARCH" in
  x86_64|amd64) EXPECT_MACHINE=3e ;;
  aarch64|arm64) EXPECT_MACHINE=b7 ;;
  *) fail 2 "不支持的 CPU 架构: $HOST_ARCH（仅支持 x86_64 与 aarch64）" 6 ;;
esac

if command -v od >/dev/null 2>&1; then
  MACHINE=$(dd if="$SRC/dockerd" bs=1 count=20 2>/dev/null | tail -c 2 | od -An -tx1 | tr -d ' \n')
  if [ -n "$MACHINE" ] && [ "$MACHINE" != "${EXPECT_MACHINE}00" ]; then
    fail 2 "安装包架构与主机不一致（主机 $HOST_ARCH）" 6
  fi
fi
step 2 success "架构校验通过: $HOST_ARCH"

# 3. 内核模块与转发参数。部分国产系统默认未加载 overlay 或未开启转发。
if command -v modprobe >/dev/null 2>&1; then
  as_root modprobe overlay >/dev/null 2>&1 || true
  as_root modprobe br_netfilter >/dev/null 2>&1 || true
fi
if [ -d /etc/sysctl.d ]; then
  printf '%s\n' \
    'net.bridge.bridge-nf-call-iptables = 1' \
    'net.bridge.bridge-nf-call-ip6tables = 1' \
    'net.ipv4.ip_forward = 1' \
    | as_root tee /etc/sysctl.d/99-docker-deploy-desktop.conf >/dev/null 2>&1 || true
  as_root sysctl --system >/dev/null 2>&1 \
    || as_root sysctl -p /etc/sysctl.d/99-docker-deploy-desktop.conf >/dev/null 2>&1 \
    || true
fi

# 4. 停止可能由发行版包管理器留下的旧服务，避免端口与 socket 冲突。
if command -v systemctl >/dev/null 2>&1; then
  as_root systemctl stop docker.socket >/dev/null 2>&1 || true
  as_root systemctl stop docker >/dev/null 2>&1 || true
fi

# 5. 安装 Docker 与 Compose 二进制。
# 部分国产系统把 /usr 挂载为只读或加了不可变属性，先探测可写目录再落盘。
BIN_DIR=/usr/bin
if ! as_root sh -c 'touch /usr/bin/.deploy-docker-probe' 2>/dev/null; then
  BIN_DIR=/usr/local/bin
fi
as_root rm -f /usr/bin/.deploy-docker-probe >/dev/null 2>&1 || true
as_root mkdir -p "$BIN_DIR" /usr/local/bin /usr/libexec/docker/cli-plugins \
  /usr/local/lib/docker/cli-plugins /usr/lib/docker/cli-plugins
# 不使用 cp -a：它会把临时目录的 SELinux 上下文一起带到 /usr/bin，
# 在 enforcing 的麒麟/统信/openEuler 上会导致 dockerd 无法执行。
as_root cp -Rf "$SRC/." "$BIN_DIR/"
for binary in docker dockerd containerd containerd-shim-runc-v2 ctr docker-init docker-proxy runc; do
  if [ -f "$BIN_DIR/$binary" ]; then
    as_root chmod 0755 "$BIN_DIR/$binary"
  fi
done
if command -v restorecon >/dev/null 2>&1; then
  as_root restorecon -R "$BIN_DIR" /usr/local/bin /usr/libexec/docker /usr/local/lib/docker \
    /usr/lib/docker >/dev/null 2>&1 || true
fi
as_root chown root:root "$BIN_DIR/docker" "$BIN_DIR/dockerd" >/dev/null 2>&1 || true
DOCKER_BIN=$BIN_DIR/docker
DOCKERD_BIN=$BIN_DIR/dockerd
step 3 success "Docker 核心二进制已安装到 $BIN_DIR"

if [ -f "$ENGINE_DIR/docker-compose" ]; then
  as_root cp -f "$ENGINE_DIR/docker-compose" /usr/local/bin/docker-compose
  as_root chmod 0755 /usr/local/bin/docker-compose
  as_root cp -f "$ENGINE_DIR/docker-compose" /usr/libexec/docker/cli-plugins/docker-compose
  as_root chmod 0755 /usr/libexec/docker/cli-plugins/docker-compose
  as_root cp -f "$ENGINE_DIR/docker-compose" /usr/local/lib/docker/cli-plugins/docker-compose
  as_root chmod 0755 /usr/local/lib/docker/cli-plugins/docker-compose
  as_root mkdir -p /usr/lib/docker/cli-plugins
  as_root cp -f "$ENGINE_DIR/docker-compose" /usr/lib/docker/cli-plugins/docker-compose
  as_root chmod 0755 /usr/lib/docker/cli-plugins/docker-compose
  step 4 success "Docker Compose 已安装到 CLI 插件目录"
else
  step 4 success "离线目录未包含 Docker Compose，跳过"
fi

# 6. daemon.json。已有配置不覆盖，避免破坏用户自定义的镜像加速或存储配置。
if [ -f /etc/docker/daemon.json ]; then
  step 5 success "已保留现有 /etc/docker/daemon.json"
else
  IPTABLES=true
  # 非登录 shell 的 PATH 常常不含 /usr/sbin，国产系统上容易误判为缺失。
  if ! command -v iptables >/dev/null 2>&1 \
    && [ ! -x /usr/sbin/iptables ] && [ ! -x /sbin/iptables ] \
    && [ ! -x /usr/sbin/iptables-nft ] && [ ! -x /sbin/iptables-nft ]; then
    IPTABLES=false
  fi
  # IPv6 端口发布依赖 ip6tables，且必须同时开 experimental；缺任一项，
  # 宿主机 IPv6 地址上的已发布端口就没有 DNAT 规则接管。
  IP6TABLES=true
  if ! command -v ip6tables >/dev/null 2>&1 \
    && [ ! -x /usr/sbin/ip6tables ] && [ ! -x /sbin/ip6tables ] \
    && [ ! -x /usr/sbin/ip6tables-nft ] && [ ! -x /sbin/ip6tables-nft ]; then
    IP6TABLES=false
  fi
  # docker-proxy 会把容器看到的客户端 IP 换成容器网关，登录日志里的访客 IP 就失真；
  # 没有 iptables 时端口只能靠 docker-proxy 转发，此时不能关掉它。
  USERLAND_PROXY=false
  if [ "$IPTABLES" != "true" ]; then
    USERLAND_PROXY=true
  fi
  as_root mkdir -p /etc/docker
  cat <<EOF | as_root tee /etc/docker/daemon.json >/dev/null
{
  "log-driver": "json-file",
  "log-opts": {
    "max-size": "100m",
    "max-file": "3"
  },
  "live-restore": true,
  "iptables": $IPTABLES,
  "experimental": $IP6TABLES,
  "ip6tables": $IP6TABLES,
  "userland-proxy": $USERLAND_PROXY,
  "selinux-enabled": false
}
EOF
  step 5 success "已写入 /etc/docker/daemon.json"
  if [ "$IPTABLES" = false ]; then
    step 5 success "未检测到 iptables，已关闭 Docker 的 iptables 管理；容器网络可能受限"
  fi
fi

# 7. 注册并启动服务。优先 systemd，缺失时回退到 SysV init 脚本。
collect_logs() {
  if command -v journalctl >/dev/null 2>&1 && [ -d /run/systemd/system ]; then
    as_root journalctl -u docker -n 20 --no-pager 2>/dev/null | tail -n 20
  fi
  if [ -f /var/log/docker.log ]; then
    tail -n 20 /var/log/docker.log 2>/dev/null
  fi
}

needs_iptables_fallback() {
  collect_logs | grep -Eqi 'iptables|nftables|firewalld|failed to create.*chain|operation not permitted'
}

if command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ]; then
  if [ -f /etc/systemd/system/docker.service ]; then
    as_root cp -f /etc/systemd/system/docker.service \
      /etc/systemd/system/docker.service.deploy-desktop.bak >/dev/null 2>&1 || true
  fi
  cat <<UNIT | as_root tee /etc/systemd/system/docker.service >/dev/null
[Unit]
Description=Docker Application Container Engine
Documentation=https://docs.docker.com
After=network-online.target firewalld.service containerd.service
Wants=network-online.target

[Service]
Type=notify
ExecStart=$DOCKERD_BIN
ExecReload=/bin/kill -s HUP \$MAINPID
TimeoutSec=0
RestartSec=2
Restart=always
LimitNOFILE=infinity
LimitNPROC=infinity
LimitCORE=infinity
TasksMax=infinity
Delegate=yes
KillMode=process
OOMScoreAdjust=-500

[Install]
WantedBy=multi-user.target
UNIT
  as_root systemctl daemon-reload
  as_root systemctl enable docker >/dev/null 2>&1 || true
  if as_root systemctl restart docker; then
    step 6 success "systemd 服务已启动"
  elif needs_iptables_fallback; then
    as_root mkdir -p /etc/systemd/system/docker.service.d
    cat <<DROPIN | as_root tee /etc/systemd/system/docker.service.d/deploy-desktop.conf >/dev/null
[Service]
ExecStart=
ExecStart=$DOCKERD_BIN --iptables=false
DROPIN
    as_root systemctl daemon-reload
    if as_root systemctl restart docker; then
      step 6 success "systemd 服务已启动（已关闭 iptables 管理）"
    else
      collect_logs >&2 || true
      fail 7 "启动 Docker 服务失败，已关闭 iptables 管理后重试仍未成功" 7
    fi
  else
    collect_logs >&2 || true
    fail 7 "启动 Docker 服务失败，请查看上方日志" 7
  fi
else
  cat <<EOF | as_root tee /etc/init.d/docker >/dev/null
#!/bin/sh
DOCKERD=$DOCKERD_BIN
DOCKER=$DOCKER_BIN
EOF
  cat <<'INIT' | as_root tee -a /etc/init.d/docker >/dev/null
### BEGIN INIT INFO
# Provides:          docker
# Required-Start:    $network $remote_fs
# Required-Stop:     $network $remote_fs
# Default-Start:     2 3 4 5
# Default-Stop:      0 1 6
# Short-Description: Docker Application Container Engine
### END INIT INFO

PIDFILE=/var/run/docker.pid

start() {
  if [ -f "$PIDFILE" ] && kill -0 "$(cat "$PIDFILE")" 2>/dev/null; then
    running=1
  else
    rm -f "$PIDFILE"
    # DOCKERD 可能带附加参数（如 --iptables=false），因此不做整体引用。
    nohup $DOCKERD >>/var/log/docker.log 2>&1 &
    running=0
  fi
  count=0
  while [ "$count" -lt 30 ]; do
    if [ -S /var/run/docker.sock ] && "$DOCKER" info >/dev/null 2>&1; then
      return 0
    fi
    count=$((count + 1))
    sleep 1
  done
  [ "$running" = 1 ] || tail -n 20 /var/log/docker.log >&2 2>/dev/null || true
  return 1
}

stop() {
  if [ -f "$PIDFILE" ]; then
    pid=$(cat "$PIDFILE")
    kill "$pid" 2>/dev/null || true
    count=0
    while [ "$count" -lt 20 ] && kill -0 "$pid" 2>/dev/null; do
      count=$((count + 1))
      sleep 1
    done
    kill -9 "$pid" 2>/dev/null || true
    rm -f "$PIDFILE"
  fi
}

case "$1" in
  start) start ;;
  stop) stop ;;
  restart) stop; sleep 1; start ;;
  status) [ -f "$PIDFILE" ] && kill -0 "$(cat "$PIDFILE")" 2>/dev/null ;;
  *) echo "用法: $0 {start|stop|restart|status}" >&2; exit 2 ;;
esac
INIT
  as_root chmod 0755 /etc/init.d/docker
  if command -v chkconfig >/dev/null 2>&1; then
    as_root chkconfig --add docker >/dev/null 2>&1 || true
    as_root chkconfig docker on >/dev/null 2>&1 || true
  elif command -v update-rc.d >/dev/null 2>&1; then
    as_root update-rc.d docker defaults >/dev/null 2>&1 || true
  fi
  as_root /etc/init.d/docker stop >/dev/null 2>&1 || true
  sleep 1
  if as_root /etc/init.d/docker start; then
    step 6 success "已通过 init 脚本启动 Docker"
  elif needs_iptables_fallback; then
    as_root sed -i "s#^DOCKERD=.*#DOCKERD=\"$DOCKERD_BIN --iptables=false\"#" /etc/init.d/docker >/dev/null 2>&1 || true
    as_root /etc/init.d/docker stop >/dev/null 2>&1 || true
    sleep 1
    if as_root /etc/init.d/docker start; then
      step 6 success "已通过 init 脚本启动 Docker（已关闭 iptables 管理）"
    else
      collect_logs >&2 || true
      fail 7 "启动 Docker 服务失败，已关闭 iptables 管理后重试仍未成功" 7
    fi
  else
    collect_logs >&2 || true
    fail 7 "启动 Docker 服务失败，请查看上方日志" 7
  fi
fi

# 8. 用户组：非 root 用户加入 docker 组，当前会话仍可能需要重新登录。
if ! (getent group docker 2>/dev/null || grep -q '^docker:' /etc/group 2>/dev/null); then
  as_root groupadd docker >/dev/null 2>&1 || true
fi
if [ "$(id -u)" -ne 0 ]; then
  as_root usermod -aG docker "$(id -un)" >/dev/null 2>&1 || true
fi

# 9. 验证。非 root 且尚未重新登录时，通过 as_root 访问 daemon。
sleep 2
run_docker_check() {
  if "$DOCKER_BIN" "$@" >/dev/null 2>&1; then
    return 0
  fi
  if [ "$SUDO_MODE" != "root" ]; then
    as_root "$DOCKER_BIN" "$@" >/dev/null 2>&1
    return $?
  fi
  return 1
}
docker_check_output() {
  if "$DOCKER_BIN" "$@" 2>/dev/null; then
    return 0
  fi
  if [ "$SUDO_MODE" != "root" ]; then
    as_root "$DOCKER_BIN" "$@" 2>/dev/null
    return $?
  fi
  return 1
}
if ! run_docker_check info; then
  collect_logs >&2 || true
  fail 8 "Docker 已安装但守护进程未就绪" 8
fi
step 7 success "Docker 守护进程运行正常: $(docker_check_output --version | head -n 1)"

if run_docker_check compose version; then
  step 8 success "Docker Compose 可用: $(docker_check_output compose version | head -n 1)"
elif [ -x /usr/local/bin/docker-compose ]; then
  step 8 success "Docker Compose 可用: $(/usr/local/bin/docker-compose --version 2>/dev/null | head -n 1)"
else
  fail 8 "Docker Compose 未生效，请确认离线目录包含 docker-compose" 8
fi
