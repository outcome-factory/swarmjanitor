#!/bin/sh
# outside sampler: sysctl pressure level + iostat idle, every 2s, for $1 seconds
end=$(( $(date +%s) + $1 ))
/usr/sbin/iostat -n 0 -w 2 | while read -r us sy id rest; do
  case "$id" in ""|*[!0-9]*) continue;; esac
  p=$(sysctl -n kern.memorystatus_vm_pressure_level)
  printf '{"t":%s,"pressure":%s,"cpuPct":%s}\n' "$(( $(date +%s) * 1000 ))" "$p" "$((100-id))"
  [ "$(date +%s)" -ge "$end" ] && { pkill -P $$; exit 0; }
done
