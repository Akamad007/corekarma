#!/bin/bash
# PID 1 in a disposable PID, IPC, UTS, cgroup and mount namespace.
# Use private systemd units and a minimal /etc. Expose only the current
# fixture's synthetic PKI, read-only OS tools and the delegated cgroup.
set -euo pipefail
test "$$" -eq 1
grep -q '^0::/$' /proc/self/cgroup
# Read our outer PID before switching to the private procfs.
while read -r key host inner; do
  if [[ $key == NSpid: ]]; then
    test "$inner" = 1
    echo "$host" >child
    break
  fi
done </proc/self/status
umask 022
mkdir -p root/{proc,sys,dev,run,tmp,etc/systemd/system,usr/{lib,bin,sbin,local/bin},opt,var/{lib,log},root}
mount --bind root root
cd root
mkdir -p home var/tmp
chmod 1777 var/tmp
install -d -m 0700 -o 10001 -g 10001 var/lib/corekarma
mount --bind ../state var/lib/corekarma
install -d -m 0750 -o 0 -g 10001 etc/corekarma
cp -a ../app opt/corekarma
cp -a ../aws usr/local/bin/aws
# ProtectSystem=strict leaves the fake transport a private writable /tmp.
sed -i 's|(home / "calls")|Path("/tmp/calls")|' usr/local/bin/aws
install -m 0644 "$1/corekarma@.service" etc/systemd/system/
install -D -m 0644 "$1/serve.conf" etc/systemd/system/corekarma@serve.service.d/serve.conf
# PrivateDevices requires working devpts. Never bind the VM's /dev tree.
mount -t proc proc proc -o nosuid,nodev,noexec
mount -t sysfs sysfs sys -o ro,nosuid,nodev,noexec
mount -t cgroup2 none sys/fs/cgroup -o nosuid,nodev,noexec
mount -t tmpfs tmpfs dev -o mode=755,nosuid
mkdir dev/pts dev/shm
mount -t devpts devpts dev/pts -o newinstance,ptmxmode=0666,mode=0620
ln -s pts/ptmx dev/ptmx
for f in null full zero random urandom tty; do touch "dev/$f"; mount --bind "/dev/$f" "dev/$f"; done
touch dev/console
mount --bind /dev/null dev/console
ln -s /proc/self/fd dev/fd
mount -t tmpfs tmpfs run -o mode=755,nosuid,nodev
mount -t tmpfs tmpfs tmp -o mode=1777,nosuid,nodev
for d in bin lib sbin lib64; do
  if [[ -d /usr/$d ]]; then
    mkdir -p "usr/$d"
    mount --bind "/usr/$d" "usr/$d"
    mount -o remount,bind,ro "usr/$d"
    ln -s "usr/$d" "$d"
  fi
done
ln -s ../usr/lib/os-release etc/os-release
printf '%s\n' 'root:x:0:0:root:/root:/bin/bash' 'corekarma:x:10001:10001::/nonexistent:/usr/sbin/nologin' >etc/passwd
printf '%s\n' 'root:x:0:' 'corekarma:x:10001:' 'systemd-journal:x:999:' >etc/group
printf 'passwd: files\ngroup: files\nhosts: files\n' >etc/nsswitch.conf
printf '127.0.0.1 localhost\n' >etc/hosts
echo "$2 $3" >>etc/hosts
if [[ -n $4 ]]; then
  echo "$5 pool.test" >>etc/hosts
  echo 'compute-pool:x:10002:10002::/var/lib/compute-pool-agent:/usr/sbin/nologin' >>etc/passwd
  echo 'compute-pool:x:10002:' >>etc/group
  install -m 0755 "$4/bin/compute-agent" usr/local/bin/
  install -m 0644 "$4"/deploy/compute-pool-{agent,helper}.service etc/systemd/system/
  # Fixed free space and no Docker socket. This host must never offer work.
  mkdir var/lib/compute-pool
  mount -t tmpfs -o size=128M,mode=0700,nosuid,nodev,noexec tmpfs var/lib/compute-pool
  printf '[Unit]\nDescription=Test dependency only\n[Service]\nType=oneshot\nExecStart=/usr/bin/true\nRemainAfterExit=yes\n' >etc/systemd/system/docker.service
fi
ln -s /proc/self/mounts etc/mtab
printf 'test-pool\n' >etc/hostname

for target in basic sysinit network-online multi-user sockets paths timers slices local-fs swap; do
 printf '[Unit]\nDescription=Fixture %s\nDefaultDependencies=no\n' "$target" >"etc/systemd/system/$target.target"
done
printf '[Unit]\nDescription=Fixture\nWants=basic.target systemd-journald.service\nAfter=basic.target systemd-journald.service\n' >etc/systemd/system/default.target
cp /usr/lib/systemd/system/systemd-journald{.socket,-dev-log.socket,.service} etc/systemd/system/
exec env -i container=ck-fixture PATH=/usr/sbin:/usr/bin \
  SYSTEMD_UNIT_PATH=/etc/systemd/system SYSTEMD_GENERATOR_PATH=/nonexistent \
  SYSTEMD_ENVIRONMENT_GENERATOR_PATH=/nonexistent chroot . /usr/lib/systemd/systemd \
  --system --unit=default.target --log-target=journal-or-kmsg --log-level=info
