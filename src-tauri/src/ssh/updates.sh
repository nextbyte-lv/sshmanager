# Everything here is readable without root, so the status check never asks for sudo.
export LC_ALL=C

echo "@@os"
cat /etc/os-release 2>/dev/null

echo "@@apt"
command -v apt-get >/dev/null 2>&1 && echo present

# Every age is computed against the remote clock, never the local PC's.
echo "@@clock"
echo "now $(date +%s)"
echo "uptime $(cut -d' ' -f1 /proc/uptime 2>/dev/null)"
echo "uid $(id -u)"

# update-success-stamp is only written by apt.systemd.daily; a manual `apt update` touches the lists instead.
echo "@@refreshed"
for path in /var/lib/apt/periodic/update-success-stamp /var/lib/apt/lists /var/lib/apt/lists/partial; do
  [ -e "$path" ] && stat -c '%Y' "$path" 2>/dev/null
done

# Rewritten on every install, upgrade and removal, and world-readable, unlike /var/log/apt/history.log.
echo "@@changed"
stat -c '%Y' /var/lib/dpkg/status 2>/dev/null

echo "@@pending"
apt list --upgradable 2>/dev/null

echo "@@reboot"
[ -f /var/run/reboot-required ] && echo required
cat /var/run/reboot-required.pkgs 2>/dev/null

# Plain Debian only creates reboot-required with update-notifier-common or needrestart installed.
echo "@@kernel"
echo "running $(uname -r)"
newest=$(ls -t /boot/vmlinuz-* 2>/dev/null | head -n 1)
[ -n "$newest" ] && echo "newest ${newest#/boot/vmlinuz-}"

# The service knows how its last run ended, but only since boot. The timer remembers its last run
# across reboots; `systemctl show` timestamps are human-formatted, hence list-timers JSON, and the
# stamp file's mtime for systemd too old to have JSON output.
echo "@@auto"
[ -x /usr/bin/unattended-upgrade ] && echo installed
apt-config dump 2>/dev/null | grep -E '^APT::Periodic::(Unattended-Upgrade|Update-Package-Lists) '
if command -v systemctl >/dev/null 2>&1; then
  systemctl show apt-daily-upgrade.service -p LoadState -p ExecMainExitTimestampMonotonic -p Result 2>/dev/null
  echo "timers $(systemctl list-timers apt-daily-upgrade.timer --all --output=json 2>/dev/null)"
fi
stat -c 'stamp %Y' /var/lib/systemd/timers/stamp-apt-daily-upgrade.timer 2>/dev/null

echo "@@end"
