set -eu
cd /root/nullnet/.stage
tar -tf client-runtime.tar >/dev/null

# Older golden templates lack the client runtime packages.
packages="iproute2 iptables libnftables1 conntrack ipset openvswitch-switch kmod procps udev iputils-ping python3"
for package in $packages; do
    if ! dpkg-query -W -f='${db:Status-Status}' "$package" 2>/dev/null | grep -qx installed; then
        apt-get update
        DEBIAN_FRONTEND=noninteractive apt-get install -y $packages
        break
    fi
done
