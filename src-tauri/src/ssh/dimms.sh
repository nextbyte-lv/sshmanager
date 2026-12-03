# On demand only, never in the 2-second sample: the DMI half needs root, which sampling must never ask for.
export LC_ALL=C

# The only source readable without root, but it exists only where an EDAC driver bound (ECC hardware, never a VM).
echo "@@edac"
for slot in /sys/devices/system/edac/mc/mc*/dimm* /sys/devices/system/edac/mc/mc*/rank*; do
  [ -d "$slot" ] || continue
  echo "slot $slot"
  for field in dimm_label dimm_location dimm_mem_type dimm_dev_type size; do
    [ -r "$slot/$field" ] || continue
    echo "$field $(cat "$slot/$field" 2>/dev/null)"
  done
done

# Parsed in Rust because dmidecode is often not installed. Mode 0400: unprivileged this prints
# nothing and the caller re-runs just the `od` under sudo. `-v` stops od collapsing repeated lines to `*`.
echo "@@dmi"
od -An -v -tx1 /sys/firmware/dmi/tables/DMI 2>/dev/null

echo "@@end"
