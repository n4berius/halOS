#!/bin/bash
# Runs inside the system, as root. Usage: check.sh memory|keep|kept|install|installed|secure|replace|replaced [web]
# For an update and the way back: check.sh fresh|before|update|after|return|again|refuse|older|unsigned [version]
# For a network without internet: check.sh close|take|cut|open [version]
# Functions that only run inside ok look unused. The number depends on the version.
# shellcheck disable=SC2317,SC2329
set -uo pipefail
stage="$1" how="${2:-}"
failed=0
ok() { # description, shell command
  local out
  if out="$(bash -o pipefail -c "$2" 2>&1)"; then echo "ok    $1"; else echo "FAIL  $1: $out"; failed=1; fi
}
engine() { # the tiny engine, from its container to a running one
  ok "an engine can be added" "halos engine add /tmp/whoami.json"
  ok "its model downloads" "halos model pull whoami tiny"
  ok "it is set up" "halos engine model whoami tiny && halos engine set whoami WHOAMI_NAME=two"
  ok "it starts" "halos engine start whoami"
}
web() { # path, JSON to send
  curl -sf -b /tmp/cookies -c /tmp/cookies -H 'x-halos: 1' "http://127.0.0.1/api/$1" ${2:+-H 'Content-Type: application/json' -d "$2"}
}
# The page's look for updates. Versions before 0.1.7 answer with an error when the host of the
# engine files is busy for a moment, so the look is repeated then.
updates_look() {
  for _ in 1 2 3; do
    web updates/check '{}' && return
    sleep 5
  done
  return 1
}
web_job_done() {
  local said=""
  for _ in $(seq 240); do
    said="$(web live)"
    case "$(jq -r .job.state <<< "$said" 2> /dev/null)" in done) return 0 ;; failed) break ;; esac
    sleep 2
  done
  echo "$said"
  return 1
}
new_page() {
  local answer
  answer="$(curl -s -o /dev/null -w '%{http_code}' -H "If-None-Match: $(cat /var/lib/halos/etag)" \
    -H 'If-Modified-Since: Thu, 01 Jan 1970 00:00:00 GMT' http://127.0.0.1/)"
  echo "$answer"
  [ "$answer" = 200 ]
}
own_memory() {
  web overview | jq .own | tee /dev/stderr | jq -e 'length == 3 and all(.memory > 0)'
}
export -f web updates_look web_job_done new_page own_memory
answers() { printf '%s\n' "$@" > /run/halos/answers; }

ok "SELinux is on" "getenforce | grep -x Enforcing"
ok "the display shows the menu" "systemctl is-active halos-menu"
case "$stage" in installed | replaced | before | update | after | return | again | refuse | older | unsigned | close | take | cut | open) live="" ;; *) live=yes ;; esac
if [ -n "$live" ]; then
  ok "it knows it isn't installed" "halos live | jq -e .live"
  ok "it is called halos" "hostname | grep -x halos || { hostnamectl >&2; false; }"
  ok "the GPU driver isn't in the first system" "! journalctl -b -o cat | grep -i 'amdgpu.*initramfs'"
  echo "Memory before anything is downloaded or picked:"; free -m
  df -h --output=target,used / /run | cat
  ok "updates explain themselves" "halos update && ! halos update download 2> /tmp/why && grep network /tmp/why"
fi

trust() { # two keys of the test
  mkdir -p /etc/halos-test; cp /tmp/*.pem /etc/halos-test/
  jq --arg a "/etc/halos-test/$1.pem" --arg b "/etc/halos-test/$2.pem" \
    '.transports.docker["ghcr.io/n4berius/halos"][0].keyPaths = [$a, $b]' /etc/containers/policy.json > /run/policy.json
  cat /run/policy.json > /etc/containers/policy.json
  # Where the approval is read depends on the real address, not on the one the image is known by.
  printf 'docker:\n  10.0.2.2:5000:\n    use-sigstore-attachments: true\n' > /etc/containers/registries.d/test.yaml
}
# The test's registry in place of ghcr.io.
registry() {
  # From 0.0.7 on a machine asks for an approval. The test's keys take the place of halOS's.
  if [ -d /usr/share/halos/keys ]; then
    ok "updates of halOS need its approval" "jq -e '.transports.docker[\"ghcr.io/n4berius/halos\"] == [{type: \"sigstoreSigned\", keyPaths: [\"/usr/share/halos/keys/main.pem\", \"/usr/share/halos/keys/spare.pem\"], signedIdentity: {type: \"matchRepository\"}}]' $([ -e /usr/etc ] && echo /usr)/etc/containers/policy.json"
    trust main spare
  fi
  # On the closed network halOS itself says where the registry is.
  [ ! -e /etc/halos-test/closed ] || return 0
  printf '[[registry]]\nprefix = "ghcr.io/n4berius"\nlocation = "10.0.2.2:5000"\ninsecure = true\n' > /etc/containers/registries.conf.d/test.conf
}
web_install() { # keep, erase
  ok "halos_admin signs in on the web" "web login '{\"name\":\"halos_admin\",\"password\":\"vm-test-password\"}'"
  ok "the web UI starts an install" "web live/begin '{\"what\":\"install\",\"disk\":\"vda\",\"keep\":$1,\"erase\":$2,\"code\":\"4821\",\"password\":\"vm-test-password\"}'"
  ok "halOS installs itself" "web_job_done"
}
its_own() {
  ok "it runs from its own disk" "halos live | jq -e '.live | not'"
  ok "the installer's kernel arguments arrived" "grep -qw iommu=pt /proc/cmdline"
  ok "it follows the halOS image" "bootc status | grep ghcr.io/n4berius/halos:edge"
  ok "the start menu waits and names halOS" "grep -x 'set timeout=5' /boot/grub2/custom.cfg && grep -h '^title halOS [0-9]' /boot/loader/entries/*.conf"
  ok "the firmware's list has halOS" "efibootmgr | tee /dev/stderr | grep -E '^Boot[0-9A-F]+\*? halOS'"
  ok "it is called halos" "hostname | grep -x halos || { hostnamectl >&2; false; }"
  ok "the settings opened by themselves" "halos vault status | grep -x open"
}
sign_in() {
  ok "halos_admin signs in on the web" "web login '{\"name\":\"halos_admin\",\"password\":\"vm-test-password\"}'"
}
add_key() { ok "an API key can be made" "web keys '{\"name\":\"$1\",\"kind\":\"user\"}' | jq -e .secret"; }
# The firmware's own start menu, without the names halOS had there.
entries() { efibootmgr | grep -E '^Boot(Order|[0-9A-F]{4})' | sed -E 's/ (Fedora|halOS)\t/ this\t/'; }
export -f entries
kept() {
  ok "it runs version $how" "halos version | grep -xF 'halOS $how'"
  ok "it follows the halOS image" "bootc status | grep ghcr.io/n4berius/halos:edge"
  ok "the settings opened by themselves" "halos vault status | grep -x open"
  ok "the model was kept" "halos model list | grep -A1 'whoami tiny' | grep ', downloaded'"
  sign_in
  ok "the API key from before the update is there" "web keys | jq -e 'any(.name == \"before\")'"
}
# A model of the user's whose maker removed the refusals, as 0.0.4 kept one: with that in its name.
no_refusals() {
  mkdir -p /var/lib/halos/secure/models
  jq '[.models[0] | .id = "mine" | .name = "Mine (refusals removed)" | .tags = ["Refusals removed"]]' /tmp/whoami.json \
    > /var/lib/halos/secure/models/whoami.json
  ok "a model without refusals downloads" "halos model pull whoami mine"
  ok "it runs" "halos engine model whoami mine && halos engine set whoami WHOAMI_NAME=two && halos engine start whoami"
}
mine="any(.engines[]; .id == \\\"whoami\\\" and .model.id == \\\"mine\\\" and"
row='.items[] | select(.id == \"halos\")'
case "$stage" in
  # An update as people do it, on the web page.
  fresh)
    registry
    # The installer before 0.0.4 let mount guess the file system, and at times it didn't find XFS.
    # This test is about what comes after the install.
    modprobe xfs
    web_install false true
    ;;
  before)
    registry
    engine
    ok "a recovery key can be made" "halos vault recovery-key"
    entries > /var/lib/halos/entries
    sign_in
    add_key before
    # What a browser remembers of the page.
    curl -sI http://127.0.0.1/ | tr -d '\r' | sed -n 's/^etag: //Ip' > /var/lib/halos/etag
    no_refusals
    ;;
  update)
    registry
    sign_in
    ok "the web page offers version $how" "updates_look | tee /dev/stderr | jq -e \"$row | .available == \\\"$how\\\"\""
    [ "$failed" = 0 ] || bootc status --format=json | jq -c '.status | {booted, staged, rollback} | map_values({image, cachedUpdate}?)'
    # Why the page had no answer: its own words, and what halosd wrote.
    if [ "$failed" != 0 ]; then
      curl -s -b /tmp/cookies -H 'x-halos: 1' -H 'Content-Type: application/json' -d '{}' http://127.0.0.1/api/updates/check || true
      echo
      journalctl -b --no-pager -u 'halos*' | tail -n 40
    fi
    ok "the update starts" "web updates/halos/install '{}'"
    exit "$failed"
    ;;
  after)
    kept
    ok "a browser that knows the old page gets the new one" new_page
    add_key after
    # It started by itself after the update. Somebody who starts it has to accept the warning.
    ok "the model without refusals still runs" "for _ in \$(seq 40); do curl -sf http://127.0.0.1:8080/ | grep -x 'Name: two' && exit; sleep 3; done; exit 1"
    ok "it has its maker's name and the warning" "web overview | tee /dev/stderr | jq -e \"$mine .model.name == \\\"Mine\\\" and .model.refusals_removed and (.model.accepted | not))\""
    ok "it stops" "web engines/whoami/stop '{}'"
    ok "it doesn't start before the warning is accepted" "! web engines/whoami/start '{}' && ! halos engine status | grep 'is running on port'"
    ok "the warning can be accepted" "web models/accept '{\"repo\":\"$(jq -r '.models[0].repo' /tmp/whoami.json)\"}'"
    ok "then it starts" "web engines/whoami/start '{}'"
    ok "the memory of halOS itself is counted" own_memory
    ok "the web page offers the way back" "web updates | tee /dev/stderr | jq -e \"$row | .previous != null and .available == null\""
    ok "the start menu waits, and has both versions" "grep -x 'set timeout=5' /boot/grub2/custom.cfg && grep -h ^title /boot/loader/entries/*.conf | tee /dev/stderr | grep -c . | grep -x 2"
    ok "the firmware's menu says halOS instead of Fedora" "efibootmgr | tee /dev/stderr | grep -E '^Boot[0-9A-F]{4}\*? halOS' && ! efibootmgr | grep Fedora"
    ok "it has the same entries in the same order" "entries | diff /var/lib/halos/entries -"
    ok "the start menu names the new one" "grep -hF 'title halOS $how' /boot/loader/entries/*.conf"
    ;;
  # A version that nobody approved, or someone else did.
  refuse)
    registry
    sign_in
    ok "the web page says why there is no update" "! web updates/check '{}' && curl -s -b /tmp/cookies -H 'Content-Type: application/json' -H 'x-halos: 1' -d '{}' http://127.0.0.1/api/updates/check | tee /dev/stderr | grep \"isn't approved with halOS's key\""
    ok "it isn't downloaded" "! halos update download 2> /tmp/why && grep \"isn't approved\" /tmp/why"
    ok "nothing waits for a restart" "bootc status --format=json | jq -e '.status.staged == null'"
    ok "it stays on version $how" "bootc status --format=json | jq -e '.status.booted.image.version == \"$how\"'"
    exit "$failed"
    ;;
  # An older version that was approved once, offered again by someone else.
  older)
    registry
    sign_in
    ok "an older version isn't offered" "updates_look | tee /dev/stderr | jq -e \"$row | .available == null and .downloaded == null\""
    ok "it isn't used" "! halos update download 2> /tmp/why && grep \"isn't newer\" /tmp/why && ! halos update apply"
    exit "$failed"
    ;;
  unsigned)
    registry
    ok "it is refused at first" "! halos update download"
    ok "it can be taken without an approval" "halos update download --unsigned"
    ok "it waits for a restart" "bootc status --format=json | jq -e '.status.staged.image.version == \"$how\"'"
    ok "the next one needs an approval again" "! grep policy.json /proc/self/mounts && jq -e '.transports.docker[\"ghcr.io/n4berius/halos\"][0].type == \"sigstoreSigned\"' /etc/containers/policy.json && ! bootc upgrade --check"
    exit "$failed"
    ;;
  # As if halOS Nexus had paired with the machine and set it to a network without internet.
  close)
    rm /etc/containers/registries.conf.d/test.conf /etc/containers/registries.d/test.yaml
    touch /etc/halos-test/closed
    install -m 600 /tmp/link.json /var/lib/halos/secure/link.json
    ok "halOS starts again" "systemctl restart halosd && for _ in \$(seq 30); do curl -sf http://127.0.0.1/ > /dev/null && exit; sleep 1; done; exit 1"
    ok "halOS says where containers come from now" "grep -x 'location = \"127.0.0.1:8742/ghcr.io\"' /etc/containers/registries.conf.d/50-halos-nexus.conf && grep 127.0.0.1:8742/ghcr.io/n4berius/halos /etc/containers/registries.d/halos-nexus.yaml"
    sign_in
    ok "the web page looks for updates through Nexus" "updates_look"
    exit "$failed"
    ;;
  # The approved one, through Nexus.
  take)
    sign_in
    ok "the web page offers version $how" "updates_look | tee /dev/stderr | jq -e \"$row | .available == \\\"$how\\\"\""
    ok "it is downloaded" "halos update download"
    ok "it waits for a restart" "bootc status --format=json | jq -e '.status.staged.image.version == \"$how\"'"
    exit "$failed"
    ;;
  # Without Nexus there is no other way.
  cut)
    ok "nothing is looked up" "! bootc upgrade --check"
    ok "nothing is downloaded" "! halos update download"
    exit "$failed"
    ;;
  open)
    rm /var/lib/halos/secure/link.json /etc/halos-test/closed
    ok "halOS starts again" "systemctl restart halosd && sleep 5"
    ok "the settings for containers are gone" "[ ! -e /etc/containers/registries.conf.d/50-halos-nexus.conf ] && [ ! -e /etc/containers/registries.d/halos-nexus.yaml ]"
    exit "$failed"
    ;;
  return)
    sign_in
    echo "The machine goes back now."
    web updates/halos/back '{}'
    ok "every page hears that it restarts" "for _ in \$(seq 60); do web overview | jq -e .restarting && exit; sleep 0.5; done; exit 1"
    exit "$failed"
    ;;
  again)
    kept
    ok "the model without refusals is still the one in use" "web overview | tee /dev/stderr | jq -e \"$mine true)\""
    ok "the API key from after the update is there" "web keys | jq -e 'any(.name == \"after\")'"
    ok "the web page offers the update again" "updates_look | tee /dev/stderr | jq -e \"$row | .available != null or .downloaded != null\""
    ;;
  memory)
    ok "everything is in memory" "halos live | jq -e '.in_memory and .disk == null'"
    ok "the empty disk is found" "halos live disks | jq -e 'length == 1 and .[0].name == \"vda\" and .[0].has == \"nothing\"'"
    ok "there is no recovery key to make" "! halos vault recovery-key 2> /tmp/why && grep 'in memory' /tmp/why"
    engine
    answers disk=vda keep=no erase=no
    ok "a disk isn't erased without a yes" "! halos live keep /run/halos/answers && [ -z \"\$(wipefs -n --noheadings /dev/vda)\" ]"
    answers disk=vda keep=no erase=no
    ok "nor for an install" "! halos live install /run/halos/answers && [ -z \"\$(wipefs -n --noheadings /dev/vda)\" ]"
    ;;
  secure)
    ok "Secure Boot is on" "bootctl status 2> /dev/null | grep -i 'secure boot: enabled'"
    ok "only the internal disk is offered" "halos live disks | jq -e 'map(.name) == [\"vda\"]'"
    engine
    ;;
  keep)
    engine
    # As the web UI does it. halosd restarts on the way, and must still know who is signed in.
    ok "halos_admin signs in on the web" "web login '{\"name\":\"halos_admin\",\"password\":\"vm-test-password\"}'"
    ok "the web UI starts to keep a disk" "web live/begin '{\"what\":\"keep\",\"disk\":\"vda\",\"keep\":false,\"erase\":true,\"code\":\"4821\"}'"
    ok "models and settings move to a disk" "web_job_done"
    ok "they are on the disk" "halos live | jq -e '.disk == \"vda\" and (.in_memory | not)'"
    ok "the settings are encrypted" "cryptsetup status halos-secure | grep LUKS2 && halos vault status | grep -x open"
    ok "the model moved along" "halos model list | grep -A1 'whoami tiny' | grep ', downloaded'"
    ok "a recovery key can be made" "halos vault recovery-key"
    ;;
  kept)
    ok "the disk is used again" "halos live | jq -e '.disk == \"vda\"'"
    ok "the settings opened by themselves" "halos vault status | grep -x open"
    ;;
  install)
    registry
    if [ "$how" = web ]; then web_install true false; else
      # In a service, as the display's menu is. That gets other rights from SELinux than a sign-in.
      answers disk=vda keep=yes
      ok "halOS installs itself" "systemd-run -q --wait --pipe halos live install /run/halos/answers"
    fi
    ok "no file system of it stays mounted" "! lsblk -nro MOUNTPOINTS /dev/vda3 | grep ."
    ;;
  installed)
    its_own
    ok "the model was kept" "halos model list | grep -A1 'whoami tiny' | grep ', downloaded'"
    ok "the network start's leftovers are gone" "[ ! -e /var/lib/halos/models/.halos-live ]"
    ;;
  # A disk with another system on it, as most have: straight from a network start to an install.
  replace)
    ok "the other system's volumes are on" "lsblk -nro TYPE /dev/vda | grep -x lvm"
    ok "the disk's data is seen" "halos live disks | jq -e '.[0].has == \"data\"'"
    registry
    # An image that nobody approved isn't installed either.
    trust stranger stranger
    answers disk=vda keep=no erase=yes
    ok "an image that nobody approved isn't installed" "! said=\"\$(systemd-run -q --collect --wait --pipe halos live install /run/halos/answers 2>&1)\" && echo \"\$said\" && grep -i signature <<< \"\$said\""
    trust main spare
    web_install false true
    ;;
  replaced) its_own ;;
esac
case "$stage" in replace* | fresh) ;; *)
for _ in $(seq 40); do
  if halos engine status 2> /dev/null | grep 'is running on port' > /dev/null; then break; fi
  sleep 3
done
ok "the engine is running with the user's setting" "curl -sf http://127.0.0.1:8080/ | grep -x 'Name: two'" ;;
esac
ok "the web UI answers" "curl -sf http://127.0.0.1/ | grep -i '<html'"
# Versions before 0.1.7 don't have this. The tests of an update and of the public files start such ones too.
if [ -e /usr/lib/systemd/system/authselect-apply-changes.service.d/50-halos.conf ]; then
  ok "accounts can be looked up before services start" "[ \"\$(systemctl show -P ExecMainExitTimestampMonotonic authselect-apply-changes)\" -gt 0 ] && [ \"\$(systemctl show -P ExecMainExitTimestampMonotonic authselect-apply-changes)\" -le \"\$(systemctl show -P ActiveEnterTimestampMonotonic sysinit.target)\" ]"
fi
ok "no service failed" "systemctl --failed --no-legend; systemctl --failed --no-legend | wc -l | grep -x 0"
if [ "$failed" = 1 ]; then
  echo "--- users"
  getent passwd avahi; grep avahi /etc/passwd /usr/lib/passwd; grep -r avahi /usr/lib/sysusers.d
  grep ^passwd /etc/nsswitch.conf; ls -laZ /etc/passwd /usr/lib/passwd /etc/.updated; systemctl status --no-pager systemd-sysusers.service avahi-daemon.service
  echo "--- journal"
  journalctl -b --no-pager -p warning | tail -n 60
  journalctl -b --no-pager -u 'halos*' | tail -n 60
  journalctl -b --no-pager _UID=970 | tail -n 40
fi
journalctl -b --no-pager | grep -i 'avc.*denied' | tail -n 20
exit "$failed"
