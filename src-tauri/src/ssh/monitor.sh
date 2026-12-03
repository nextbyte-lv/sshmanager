# Sent on stdin to a bare `sh`, never via `sh -c`: fish and csh mangle the awk's `\` and `!`.
# No `set -e`: one unreadable file costs one section; `@@end`, not the exit status, marks completion.
export LC_ALL=C

echo "@@uname"
uname -s -r -m 2>/dev/null

echo "@@conf"
echo "clk_tck $(getconf CLK_TCK 2>/dev/null)"
echo "pagesize $(getconf PAGESIZE 2>/dev/null)"
echo "now $(date +%s 2>/dev/null)"

# Rate counters first, read close together before the slow process walk.
echo "@@stat"
cat /proc/stat 2>/dev/null

echo "@@uptime"
cat /proc/uptime 2>/dev/null

echo "@@netdev"
cat /proc/net/dev 2>/dev/null

echo "@@diskstats"
cat /proc/diskstats 2>/dev/null

# `cat | awk`, never `awk '...' /proc/[0-9]*/stat`: a pid exiting mid-glob is fatal to awk and truncates the list.
echo "@@procs"
cat /proc/[0-9]*/stat 2>/dev/null | awk '
  {
    # comm may hold spaces and parentheses, so split on the LAST closing paren.
    tail = match($0, /\)[^)]*$/)
    if (tail == 0) next
    open = index($0, "(")
    if (open == 0 || tail <= open) next
    comm = substr($0, open + 1, tail - open - 1)
    n = split(substr($0, tail + 1), f, " ")
    if (n < 22) next
    gsub(/[ \t]/, "_", comm)
    # Index = proc(5) field number - 2. rss is in pages, not kB.
    print $1, f[1], f[2], f[12], f[13], f[18], f[20], f[22], comm
  }' 2>/dev/null

# A bare `user=` truncates to 8 characters; the fallbacks are for busybox ps.
echo "@@ps"
ps -e -o pid=,user:32=,args:200= 2>/dev/null ||
  ps -e -o pid=,user=,args= 2>/dev/null ||
  ps -o pid=,user=,args= 2>/dev/null

echo "@@meminfo"
cat /proc/meminfo 2>/dev/null

echo "@@loadavg"
cat /proc/loadavg 2>/dev/null

echo "@@cpuinfo"
awk -F': *' '
  /^model name/ || /^Model[ \t]*:/ || /^Hardware/ || /^cpu model/ { print $2; exit }
' /proc/cpuinfo 2>/dev/null
cat /sys/firmware/devicetree/base/model 2>/dev/null | tr -d '\000'
echo ""

echo "@@pressure"
for res in cpu io memory; do
  echo "$res $(awk '/^some/ { print $2; exit }' /proc/pressure/$res 2>/dev/null)"
done

# `-l` keeps a dead network mount from blocking the sample; busybox df lacks it.
echo "@@df"
df -P -k -l 2>/dev/null || df -P -k 2>/dev/null

echo "@@mounts"
awk '{ print $2, $3, $4 }' /proc/mounts 2>/dev/null

echo "@@cgroup"
echo "mem_max $(cat /sys/fs/cgroup/memory.max 2>/dev/null)"
echo "cpu_max $(cat /sys/fs/cgroup/cpu.max 2>/dev/null)"
echo "mem_limit_v1 $(cat /sys/fs/cgroup/memory/memory.limit_in_bytes 2>/dev/null)"
echo "cpu_quota_v1 $(cat /sys/fs/cgroup/cpu/cpu.cfs_quota_us 2>/dev/null)"
echo "cpu_period_v1 $(cat /sys/fs/cgroup/cpu/cpu.cfs_period_us 2>/dev/null)"

echo "@@blockdevs"
ls /sys/block 2>/dev/null

echo "@@sockets"
ss -H -tunaep -i state connected 2>/dev/null | head -n 6000

# Raw `ls -l`, not awk, so the elevated re-run (a sudo command line) shares one parser.
echo "@@exe"
ls -l /proc/[0-9]*/exe 2>/dev/null

echo "@@end"
