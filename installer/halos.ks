# The halOS install. plan asks the questions and prepares the disk; the rest runs by itself.
text
lang en_US.UTF-8
keyboard us
timezone Etc/UTC --utc
network --hostname=halos
rootpw --lock
%include /tmp/halos-plan.ks
bootc --source-imgref containers-storage:@TARGET_IMAGE@ --target-imgref @TARGET_IMAGE@

%pre --erroronfail --interpreter=/usr/bin/bash
# Kernel messages would draw over the questions.
dmesg -n 1 || true
if grep -qw halos.unattended=1 /proc/cmdline; then
  serial=/dev/null; [ ! -w /dev/ttyS0 ] || serial=/dev/ttyS0
  HALOS_UNATTENDED=1 /usr/libexec/halos/plan /tmp/halos-plan.ks < /dev/null 2>&1 | tee "$serial" > /dev/console
  exit "${PIPESTATUS[0]}"
fi
# A console of their own, away from Anaconda's output. Not 2 to 6: Anaconda opens shells there,
# which would read the typed password too.
chvt 8 || { echo "The installer needs a display and keyboard." > /dev/console; exit 1; }
/usr/libexec/halos/plan /tmp/halos-plan.ks < /dev/tty8 > /dev/tty8 2>&1
rc=$?
chvt 1 || true
exit $rc
%end
