#!/bin/bash
# Runs inside the installed system, as root. Usage: check.sh first|restarted|reinstalled
set -uo pipefail
stage="$1"
failed=0
ok() { # description, shell command
  local out
  if out="$(bash -o pipefail -c "$2" 2>&1)"; then echo "ok    $1"; else echo "FAIL  $1: $out"; failed=1; fi
}

ok "the installer's kernel arguments arrived" "grep -qw iommu=pt /proc/cmdline"
ok "Secure Boot is on" "bootctl status 2> /dev/null | grep -i 'secure boot: enabled'"
ok "the encrypted settings opened by themselves" "halos vault status | grep -x open"
ok "the settings are on an encrypted disk" "cryptsetup status halos-secure | grep LUKS2"
ok "the settings can't hold programs" "findmnt -no OPTIONS /var/lib/halos/secure | grep noexec"
ok "the models belong to the engine account" "stat -c %U /var/lib/halos/models | grep -x halos-engine"
ok "the display shows the menu" "systemctl is-active halos-menu"
ok "SELinux is on" "getenforce | grep -x Enforcing"
# The VM has no AMD GPU to try it on, and the image has no tool that reads the policy's rules.
ok "the rule that lets engines map the GPU is installed" "semodule -l | grep -x halos-gpu"
ok "the system follows the halOS image" "bootc status | grep ghcr.io/n4berius/halos:edge"
ok "updates can be downloaded without starting them" "bootc upgrade --help | grep -e --download-only && bootc upgrade --help | grep -e --from-downloaded"
ok "without an earlier version there is nothing to go back to" "bootc rollback --help > /dev/null && ! halos update back 2> /tmp/why && grep 'no earlier version' /tmp/why"
ok "the start menu waits and names halOS" "grep -x 'set timeout=5' /boot/grub2/custom.cfg && grep -h '^title halOS [0-9]' /boot/loader/entries/*.conf"
ok "the firmware's list has halOS" "efibootmgr | tee /dev/stderr | grep -E '^Boot[0-9A-F]+\*? halOS'"
ok "a restart can wait for a time" "halos engine restart '2099-01-01 03:00' && systemctl is-active halos-engine-later.timer && systemctl disable --now halos-engine-later.timer"
ok "a time in the past is refused" "! halos engine restart '2020-01-01 03:00'"
# shellcheck disable=SC2317,SC2329  # the checks call it, through "bash -c"
web() { # path, more arguments for curl
  curl -sf -m 20 -b /tmp/cookies -c /tmp/cookies -H 'content-type: application/json' -H 'x-halos: 1' "http://127.0.0.1$1" "${@:2}"
}
export -f web
# shellcheck disable=SC2317,SC2329
settled() { # seconds: waits until no change of address is running
  for _ in $(seq "$1"); do
    if web /api/network | jq -e '.changing == false' > /dev/null; then return 0; fi
    sleep 1
  done
  return 1
}
export -f settled
# shellcheck disable=SC2317,SC2329
kept() { # keeps the change whose answer comes in, once it is in use
  local code
  code="$(jq -re .code)" || return 1
  for _ in $(seq 90); do
    if web "/api/network/keep/$code" -X POST; then settled 10; return; fi
    sleep 1
  done
  return 1
}
export -f kept
# The two network cards that halOS isn't reached through, as a JSON list.
# shellcheck disable=SC2317,SC2329
spare() {
  web /api/network | jq -c '[.ports[] | select(.address | startswith("10.0.2.") | not) | .name]'
}
export -f spare
# shellcheck disable=SC2317,SC2329
combine() { # failover or speed
  web /api/network/bond -d "{\"ports\": $(cat /tmp/spare), \"mode\": \"$1\", \"automatic\": true}"
}
export -f combine
ok "the web service runs" "systemctl is-active halosd"
ok "the page reader runs, apart from halosd" "systemctl is-active halos-web && [ -S /run/halos-web/web.sock ]"
ok "the page reader keeps off the machine itself" "python3 -c 'import socket; s=socket.socket(socket.AF_UNIX); s.connect(\"/run/halos-web/web.sock\"); s.sendall(b\"{\\\"url\\\":\\\"http://127.0.0.1/\\\"}\\n\"); assert b\"error\" in s.recv(4096)'"
ok "USB drives can be read" "modinfo exfat ntfs3 vfat ext4"
ok "the web pages are there" "web / | grep '<title>halOS'"
ok "the web service listens for HTTPS" "ss -ltnH 'sport = :443' | grep LISTEN"
ok "the network can reach them" "firewall-cmd --query-service=http"
ok "it answers to halos.local" "for _ in \$(seq 20); do resolvectl mdns | grep -v Global | grep yes && break; sleep 1; done; busctl get-property org.freedesktop.resolve1 /org/freedesktop/resolve1 org.freedesktop.resolve1.Manager LLMNRHostname | grep -x 's \"halos\"' && ss -lunH 'sport = :5353' | grep ."
ok "nothing else answers to it" "! systemctl is-active -q avahi-daemon.service avahi-daemon.socket"
ok "nothing else is open but SSH and finding the machine" "[ -z \"\$(firewall-cmd --list-ports)\" ] && ! firewall-cmd --list-services | tr ' ' '\n' | grep -vxE 'ssh|mdns|dhcpv6-client|https?'"
ok "a wrong password is refused on the web" "! web /api/login -d '{\"name\": \"halos_admin\", \"password\": \"not the password\"}'"
ok "halos_admin signs in on the web" "web /api/login -d '{\"name\": \"halos_admin\", \"password\": \"vm test password\"}' | grep '\"ready\"'"
ok "a password set at the machine ends the sign-ins from before" "web /api/users && echo 'halos_admin:vm test password' | chpasswd && ! web /api/users"
ok "the new password signs in" "web /api/login -d '{\"name\": \"halos_admin\", \"password\": \"vm test password\"}' | grep '\"ready\"'"
ok "the web shows halos.local as an address" "web /api/system | jq -e '.addresses | index(\"http://halos.local\")'"
ok "the web lists Halogen" "web /api/overview | jq -e '.engines[] | select(.id == \"halogen\")'"
ok "the web lists llama.cpp" "web /api/overview | jq -e '.engines[] | select(.id == \"llama\")'"

case "$stage" in
  first)
    # The install's random key must be gone: only the TPM opens it.
    ok "only the TPM has a key" "cryptsetup luksDump --dump-json-metadata /dev/disk/by-partlabel/halos-secure | jq -e '.keyslots | length == 1'"
    ok "Halogen is in the list" "halos engine list | grep '^halogen '"
    # The add-on for web search, as an admin installs it. Only a real system has SELinux and
    # containers without root, which is where it failed to start.
    ok "web search starts SearXNG" "web /api/websearch -X PUT -d '{\"on\": true, \"source\": \"searxng\", \"key\": \"\", \"searches_day\": 100, \"pages_day\": 300, \"searches_month\": 1000}' && web /api/engines/searxng/install -X POST && for _ in \$(seq 150); do curl -sf -m 5 -H 'X-Forwarded-For: 127.0.0.1' http://127.0.0.1:8186/healthz && break; sleep 2; done; web /api/websearch/try -d '{}' | jq -e '.found >= 0' > /dev/null || { web /api/websearch | jq .searxng; journalctl --no-pager -o cat -n 40 _SYSTEMD_USER_UNIT=halos-searxng.service; false; }"
    ok "it loads its sources without complaint" "! journalctl --no-pager -o cat _SYSTEMD_USER_UNIT=halos-searxng.service | grep -E 'contact_url|ahmia|torch|limiter.toml|X-Forwarded-For'"
    ok "and it goes again" "web /api/websearch -X PUT -d '{\"on\": false, \"source\": \"searxng\", \"key\": \"\", \"searches_day\": 100, \"pages_day\": 300, \"searches_month\": 1000}' && for _ in \$(seq 30); do web /api/websearch | jq -e '.searxng.running | not' > /dev/null && break; sleep 2; done; web /api/engines/searxng/uninstall -X POST"
    ok "Halogen says why it can't start here" "! halos engine start halogen 2> /tmp/why && grep 'no model is chosen' /tmp/why"
    ok "the web shows the network" "web /api/network | jq -e '.ports[] | select(.connected and (.address | startswith(\"10.0.2.\")))' > /tmp/port && jq -e '.automatic and .address != \"\" and .gateway != \"\"' /tmp/port || { cat /tmp/port; false; }"
    # The same address, but fixed, so that this test stays connected.
    ok "the web sets a fixed address" "jq '{device: .name, automatic: false, address, gateway, dns}' /tmp/port > /tmp/fixed && web /api/network -X PUT -d @/tmp/fixed | jq -re .code > /tmp/code"
    ok "a visit keeps it" "for _ in \$(seq 40); do web /api/network/keep/\$(cat /tmp/code) -X POST && break; sleep 1; done; settled 10 && web /api/network | jq -e '.error == \"\" and any(.ports[]; .connected and .automatic == false)'"
    # shellcheck disable=SC2317,SC2329
    code() { # the authenticator app's: SECRET in base32
      printf '%016X' $(($(date +%s) / 30)) | basenc --base16 -d |
        openssl dgst -sha1 -mac HMAC -macopt "hexkey:$(echo "$1" | base32 -d | od -An -vtx1 | tr -d ' \n')" |
        sed 's/.* //' | { read -r h; printf '%06d' $(((0x${h:$((0x${h:39:1} * 2)):8} & 0x7fffffff) % 1000000)); }
    }
    export -f code
    ok "an authenticator app can be set up" "web /api/me/totp -d '{\"password\": \"vm test password\"}' > /tmp/totp && jq --arg c \"\$(code \$(jq -r .secret /tmp/totp))\" '{id, code: \$c}' /tmp/totp > /tmp/first && web /api/me/totp/finish -d @/tmp/first | jq -e '.recovery | length == 8'"
    ok "the password alone doesn't sign in then" "curl -sf -m 20 -H 'content-type: application/json' -H 'x-halos: 1' http://127.0.0.1/api/login -d '{\"name\": \"halos_admin\", \"password\": \"vm test password\"}' | jq -e '.code_needed'"
    ok "the display's menu takes it off again" "printf '7\nyes\n\n' | halos menu | grep 'Removed' && ! [ -e /var/lib/halos/secure/admin-factors.json ]"
    ok "the password alone signs in again" "web /api/login -d '{\"name\": \"halos_admin\", \"password\": \"vm test password\"}' | grep '\"ready\"'"
    ok "an engine can be added" "halos engine add /tmp/whoami.json"
    ok "the web offers the second drive" "web /api/system/drives | jq -e '.spare | length == 1 and .[0].name == \"vdb\"'"
    ok "the web adds it for models" "web /api/system/drives -m 120 -d '{\"disk\": \"vdb\", \"password\": \"vm test password\"}' | jq -e '.drives | length == 1'"
    ok "its model downloads" "web /api/models/download -d '{\"catalog\": \"tiny\"}' && for _ in \$(seq 60); do halos model list | grep -A1 'whoami tiny' | grep -q ', downloaded' && break; sleep 2; done; halos model pull whoami tiny"
    ok "it went to the second drive" "readlink /var/lib/halos/models/tiny | grep /var/lib/halos/drives/"
    ok "a model can be chosen" "halos engine model whoami tiny"
    ok "a setting can be changed" "halos engine set whoami WHOAMI_NAME=two"
    ok "a wrong setting is refused" "! halos engine set whoami WHOAMI_NAME=three"
    ok "the engine starts" "halos engine start whoami"
    ok "the web says there is no recovery key" "web /api/recovery-key | jq -e '.made == false'"
    ok "the web makes one" "web /api/recovery-key -d '{}' | jq -e '.key | length == 71'"
    ok "the web knows it" "web /api/recovery-key | jq -e '.made == true'"
    # As after moving the disk to another machine: closed, and no TPM key that fits.
    halos vault recovery-key > /tmp/key 2> /dev/null
    ok "a recovery key is made" "wc -c < /tmp/key | grep -x 72"
    ok "the engine stops" "halos engine stop"
    ok "the settings can be locked" "umount /var/lib/halos/secure && cryptsetup close halos-secure && systemd-cryptenroll --wipe-slot=tpm2 /dev/disk/by-partlabel/halos-secure"
    ok "settings can't be read while locked" "! halos key"
    ok "the web asks for the recovery key" "web /api/session | grep '\"locked\"'"
    # With another first letter, whatever it is: one key in sixty has no c at all.
    ok "a wrong recovery key is refused" "! sed '1{s/^c/b/;t;s/^./c/}' /tmp/key | halos vault unlock"
    ok "the recovery key unlocks" "tr -d - < /tmp/key | halos vault unlock"
    ok "the engine starts again" "halos engine start whoami"
    ok "the web tries another DNS server" "jq '.dns = \"192.0.2.53\"' /tmp/fixed > /tmp/other && web /api/network -X PUT -d @/tmp/other"
    ;;
  reinstalled)
    ok "the model was kept" "halos model list | grep -A1 'whoami tiny' | grep ', downloaded'"
    ;;
esac
ok "the model is on the second drive" "mountpoint /var/lib/halos/drives/* && test -f /var/lib/halos/models/tiny/config.json && readlink /var/lib/halos/models/tiny | grep /var/lib/halos/drives/"
# After a restart, the engine starts by itself. Before that, the TPM opened the settings with the
# key that the recovery gave it.
for _ in $(seq 60); do
  if halos engine status | grep 'is running on port' > /dev/null; then break; fi
  sleep 3
done
ok "the engine is running" "halos engine status | grep 'is running on port'"
sleep 5 # the web service looks every two seconds
ok "the web says so too" "web /api/overview | jq -e '.engines[] | select(.id == \"whoami\") | .state == \"running\"'"
ok "the web shows the engine's log" "web /api/engines/whoami/logs | jq -e '.text | test(\"port\")'"
ok "requests reach the engine through the web service" "web /v1/test | grep -x 'Name: two'"
ok "it has the user's setting" "curl -sf http://127.0.0.1:8080/ | grep -x 'Name: two'"
if [ "$stage" = first ]; then
  # Nobody visited since then.
  ok "without a visit the old settings come back" "settled 180 && web /api/network | jq -e '.error != \"\"' && ! nmcli -g ipv4.dns connection show \"halos-\$(jq -r .name /tmp/port)\" | grep 192.0.2.53"
  ok "the router can give the address again" "web /api/network -X PUT -d \"\$(jq '{device: .name, automatic: true}' /tmp/port)\" | kept && web /api/network | jq -e '.error == \"\" and any(.ports[]; .connected and .automatic)'"

  ok "the web renames the machine" "web /api/network/name -X PUT -d '{\"name\": \"attic\"}' && grep -x attic /etc/hostname && sleep 5 && busctl get-property org.freedesktop.resolve1 /org/freedesktop/resolve1 org.freedesktop.resolve1.Manager LLMNRHostname | grep -x 's \"attic\"'"
  ok "and back" "web /api/network/name -X PUT -d '{\"name\": \"halos\"}' && grep -x halos /etc/hostname && hostname | grep -x halos"
  ok "there are two more ports" "spare | tee /tmp/spare | jq -e 'length == 2'"
  ok "the web combines them" "combine failover | kept && web /api/network | jq -e '.bonds[0] | .connected and .mode == \"failover\" and .speed == 10000 and (.ports | length == 2) and .address != \"\"' && grep -c '^Slave Interface' /proc/net/bonding/bond0 | grep -x 2"
  ok "each port keeps its own hardware address" "web /api/network | jq -e '[.ports[].mac] | length == 3 and length == (unique | length)'"
  ok "a kept bond is saved" "grep -l type=bond /etc/NetworkManager/system-connections/*"
  ok "and takes them apart" "web /api/network/split -d '{\"bond\": \"bond0\"}' | kept && web /api/network | jq -e '.bonds == [] and all(.ports[]; .bond == null and .connected)' && ! ip link show bond0"
  ok "a change that waits goes back when the web service restarts" "combine speed && sleep 15 && ip link show bond0 && systemctl restart halosd && sleep 20 && ! ip link show bond0 && web /api/login -d '{\"name\": \"halos_admin\", \"password\": \"vm test password\"}' && web /api/network | jq -e '.bonds == [] and all(.ports[]; .connected) and (.error | test(\"restarted\"))'"
  ok "a switch without LACP is named" "combine speed | kept && sleep 10 && web /api/network | jq -e '.bonds[0] | .mode == \"speed\" and .no_lacp and .connected' || { web /api/network; cat /proc/net/bonding/bond0; false; }"
  # Left like this for the restart: the bond stays, and taking it apart is forgotten.
  ok "a change is left waiting" "web /api/network/split -d '{\"bond\": \"bond0\"}' && sleep 10 && ! ip link show bond0"
fi
if [ "$stage" = restarted ]; then
  ok "after a restart the kept bond is there, and the change nobody kept is gone" "web /api/network | jq -e '.changing == false and (.bonds[0] | .connected and .mode == \"speed\" and (.ports | length == 2))'"
  ok "the display's menu resets the network" "printf '1\\nr\\n\\n' | halos menu | grep 'network is reset' && sleep 15 && web /api/network | jq -e '.bonds == [] and all(.ports[]; .connected and .automatic)'"
fi
ok "accounts can be looked up before services start" "[ \"\$(systemctl show -P ExecMainExitTimestampMonotonic authselect-apply-changes)\" -gt 0 ] && [ \"\$(systemctl show -P ExecMainExitTimestampMonotonic authselect-apply-changes)\" -le \"\$(systemctl show -P ActiveEnterTimestampMonotonic sysinit.target)\" ]"
ok "no service failed" "systemctl --failed --no-legend; systemctl --failed --no-legend | wc -l | grep -x 0"

if [ "$failed" = 1 ]; then
  echo "--- disk"
  lsblk -o NAME,PARTLABEL,FSTYPE,UUID,MOUNTPOINTS
  find /var/lib/halos/secure /var/lib/halos/models -ls | head -n 60
  halos model list 2>&1 | grep -A3 whoami
  cryptsetup luksDump /dev/disk/by-partlabel/halos-secure | head -n 60
  echo "--- journal"
  journalctl -b --no-pager -p warning | grep -v CPUID | tail -n 60
  journalctl -b --no-pager -u 'halos*' | tail -n 40
  nmcli -f NAME,UUID,TYPE,DEVICE,FILENAME connection show
  journalctl -b --no-pager -u NetworkManager | tail -n 40
  journalctl -b --no-pager _UID=970 | tail -n 60
  journalctl -b --no-pager | grep -i 'avc.*denied' | tail -n 20
fi
exit "$failed"
