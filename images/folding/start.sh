#!/bin/bash
# Folding@home needs the internet and nothing near this machine. So before the client starts, the
# private and local address ranges are made unreachable in the container's own network, and then
# every capability is given up, so that nothing in here can undo it. A range that can't be closed
# stops the start.
#
# The container's own small network stays reachable: names are looked up there.
set -euo pipefail

for range in 0.0.0.0/8 10.0.0.0/8 100.64.0.0/10 169.254.0.0/16 172.16.0.0/12 192.168.0.0/16 224.0.0.0/4; do
  ip route add unreachable "$range"
done
# IPv6: the network halOS makes has none. Should it ever, the local ranges are closed too.
if [ -n "$(ip -6 route show default)" ]; then
  for range in fc00::/7 fe80::/10; do
    ip -6 route add unreachable "$range" metric 1
  done
fi

# The science program finds HIP here, when hip.sh puts it there.
export LD_LIBRARY_PATH=/run/hip

# What follows runs without any capability. HIP is tried first, as the client may at once carry on
# work that needs it. halOS stops this when something else wants the graphics, so that is heeded.
exec setpriv --bounding-set=-all --inh-caps=-all --ambient-caps=-all -- /bin/bash -c '
  trap "exit 0" TERM
  halos-hip check &
  wait $!
  halos-hip watch &
  exec "$@"' halos-folding \
  /opt/fah/fah-client --http-addresses=0.0.0.0:7396 --allow=0/0 --cpus=0 --log-color=false \
  --log-to-screen=true --log-rotate-max=3 "$@"
