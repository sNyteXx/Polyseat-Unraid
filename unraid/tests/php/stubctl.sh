#!/bin/bash
# Stub polyseatctl for UI tests: records argument vectors (unit-separator joined), answers from stub.conf.
dir=$(dirname "$0")
conf="$dir/stub.conf"
(IFS=$'\x1f'; printf '%s\n' "$*") >> "$dir/calls.log"
get() { sed -n "s/^$1=//p" "$conf" | head -n1; }
gate=$(get gate); sleep_s=$(get sleep); fail=$(get fail); mode=$(get mode)
[[ -n $sleep_s ]] && sleep "$sleep_s"
case "$1" in
  status) printf '{"state":"RUNNING","release_gate":"%s","approval_mode":"%s","version":"1.0","current":"","previous":"","controller":"t","data_dir":""}\n' "${gate:-closed}" "${mode:-signed}"; exit 0 ;;
  metrics) echo '{"load":[0.1,0.2,0.3],"cpus":4,"memory":{"total_kb":100,"available_kb":50},"daemon":{"running":false},"data_dir":null,"incus":null}'; exit 0 ;;
  list) echo '[]'; exit 0 ;;
  config-get) echo '[]'; exit 0 ;;
  logs) echo "line"; exit 0 ;;
  polyseatd-status)
    case "$(get play)" in
      up) echo '{"ok":true,"url":"https://192.168.178.24:47800","alive":true,"pid":"4242","listeners":["x"],"session":{"setup":false,"note":"<script>"},"seats":[{"name":"seat1","status":"Running","autostart":"false"},{"name":"Bad Name","status":"Running"},{"name":"seat2","status":"Stopped"}],"expires_at":2000000000}'; exit 0 ;;
      evil) echo '{"url":"javascript:alert(1)","alive":true,"seats":"x","expires_at":"soon"}'; exit 0 ;;
      broken) exit 1 ;;
      idle) echo '{"state":"idle","last_end":{"reason":"memory-floor","clean":true,"recovered":false,"ended_at":1700000000,"evil":"<x>"}}'; echo "no polyseatd session is running" >&2; exit 2 ;;
      busy) echo '{"state":"busy"}'; echo "no polyseatd session is running" >&2; exit 2 ;;
      recover) echo '{"state":"needs-recovery","reason":"memory-floor-hard","last_end":null}'; echo "no polyseatd session is running" >&2; exit 2 ;;
      recover-evil) echo '{"state":"needs-recovery","reason":"<script>alert(1)</script>","last_end":{"reason":"A B","clean":"yes","ended_at":1}}'; exit 2 ;;
      bogus-state) echo '{"state":"exploding"}'; exit 2 ;;
      *) echo "no polyseatd session is running" >&2; exit 2 ;;
    esac ;;
  board-status)
    case "$(get board)" in
      on) echo '{"state":"running","url":"https://192-168-1-10.0123456789abcdef0123456789abcdef01234567.myunraid.net:8443/","pid":4711,"rss_kb":2048,"version":"0.1.0","port":8443,"trusted":true,"note":null,"devices":[{"id":"4f0c9a1be27d","name":"Pixel","added":1766570000,"seen":1766580000,"helper":false,"notify":true,"key":"secret"}],"evil":"<b>"}'; exit 0 ;;
      off) echo '{"state":"off","url":null,"pid":null,"rss_kb":null,"version":"0.1.0","port":null,"trusted":null,"note":null,"devices":[]}'; exit 0 ;;
      self-signed) echo '{"state":"running","url":"https://192.168.1.10:8443/","pid":1,"rss_kb":1,"version":"0.1.0","port":8443,"trusted":false,"note":"browsers warn about the \u001b[31mcertificate\u001b[0m","devices":[]}'; exit 0 ;;
      closed) echo '{"state":"running","url":null,"pid":1,"rss_kb":1,"version":"0.1.0","port":8443,"trusted":null,"note":"this server has no LAN address yet","devices":[]}'; exit 0 ;;
      absent) echo '{"state":"missing","url":null,"pid":null,"rss_kb":null,"version":null,"port":null,"trusted":null,"note":null,"devices":[]}'; exit 0 ;;
      left-on) echo '{"state":"missing","url":null,"pid":null,"rss_kb":null,"version":null,"port":8443,"trusted":null,"note":null,"devices":[]}'; exit 0 ;;
      damaged) echo '{"state":"missing","url":null,"pid":null,"rss_kb":null,"version":null,"port":null,"trusted":null,"note":"not the program of this package","devices":[]}'; exit 0 ;;
      evil) echo '{"state":"<script>","url":["x"],"version":{"a":1},"port":"8443","trusted":"yes","note":7,"devices":{"id":"4f0c9a1be27d"}}'; exit 0 ;;
      broken) exit 3 ;;
      *) echo "the phone board needs an owner-mode canary build" >&2; exit 2 ;;
    esac ;;
  board-invite)
    case "$(get invite)" in
      junk) echo 'no json'; exit 0 ;;
      odd) echo '{"url":"https://evil.example/#K7QF3MXN","code":"K7QF-3MXN","until":2000000000,"qr":{"size":33,"path":"M0 0h7v1h-7z"}}'; exit 0 ;;
      *) [[ -n $fail ]] || { echo '{"url":"https://192-168-1-10.0123456789abcdef0123456789abcdef01234567.myunraid.net:8443/#K7QF3MXN","short":"192.168.1.10:8443","code":"K7QF-3MXN","until":2000000000,"qr":{"size":33,"path":"M0 0h7v1h-7z"},"evil":"<b>"}'; exit 0; } ;;
    esac ;;
  play-extend)
    case "$(get extend)" in
      capped) echo '{"ok":true,"expires_at":2000000000,"capped":true,"note":"a session ends 24 h after its start at the latest"}'; exit 0 ;;
      refused) echo "2026-12-24T00:00:00Z [error] less than 10 minutes are left" >&2; exit 2 ;;
      junk) echo 'no json'; exit 0 ;;
      *) echo '{"ok":true,"expires_at":2000000000}'; exit 0 ;;
    esac ;;
  workloads-status)
    case "$(get workloads)" in
      up) echo '{"ok":true,"state":"running","supervised":true,"enabled":true,"cgroup":true,"clean_stop_recorded":false,"pid":4711,"note":"","since":1,"updated":1900000000,"policy":{"ok":false,"violations":["instance ubuntudev: device usb","instance x: <b>bad</b>\u0001"]},"instances":[{"name":"ubuntudev","type":"container","status":"Running","autostart":"true","ips":["192.168.178.144","fe80::1","300.1.1","<i>"]},{"name":"Bad Name","status":"Running","ips":[]},{"name":"test","status":"Stopped","autostart":"false","ips":"x"}]}'; exit 0 ;;
      evil) echo '{"state":"<script>","enabled":"yes","policy":"x","instances":"x","note":5}'; exit 0 ;;
      broken) exit 1 ;;
      *) echo "the workloads daemon exists only in an owner-mode build" >&2; exit 2 ;;
    esac ;;
  incus-overview)
    case "$(get incus)" in
      up) echo '{"ok":true,"play":{"state":"running","seats":[{"name":"seat1","status":"Running","ips":["192.168.178.50","fe80::1"],"cpu_pct":12.5,"mem_bytes":1073741824,"mem_max":null},{"name":"Bad Seat","status":"Running"},{"name":"seat2","status":"Stopped","ips":[],"cpu_pct":null,"mem_bytes":null,"mem_max":null}]},"workloads":{"state":"running","memory_max_mb":28672,"cpus":"0-15","instances":[{"name":"ubuntudev","status":"Running","autostart":true,"ips":["192.168.178.144","<i>"],"cpu_pct":3,"mem_bytes":4294967296,"mem_max":8589934592,"evil":"<b>"},{"name":"x","status":"Stopped","autostart":"true","ips":"x","cpu_pct":"high","mem_bytes":-1}]}}'; exit 0 ;;
      evil) echo '{"play":"x","workloads":{"state":"<script>","memory_max_mb":"lots","cpus":"a;b","instances":"x"}}'; exit 0 ;;
      broken) exit 1 ;;
      *) echo "the workloads daemon exists only in an owner-mode build" >&2; exit 2 ;;
    esac ;;
esac
if [[ -n $fail && $fail != 0 ]]; then get stderr | base64 -d >&2; exit "$fail"; fi
echo "done" >&2
exit 0
