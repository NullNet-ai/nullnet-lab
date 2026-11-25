set -eu
cd /root/nullnet/.stage
modprobe nf_conntrack
limit=$(sysctl -n net.netfilter.nf_conntrack_max)
if [ "$limit" -lt 1048576 ]; then limit=1048576; fi
printf '%s\n' nf_conntrack > /etc/modules-load.d/nullnet-conntrack.conf
printf 'net.netfilter.nf_conntrack_max = %s\n' "$limit" > /etc/sysctl.d/99-nullnet-conntrack.conf
sysctl -p /etc/sysctl.d/99-nullnet-conntrack.conf

mkdir -p ../members/nullnet-client
cd ../members/nullnet-client
rm -rf -- ./vxlan_scripts ./unique-host.sh ./nullnet-networkmanager.conf ./nullnet-udev.rules
tar -xf ../../.stage/client-runtime.tar
if [ -f nullnet-networkmanager.conf ]; then
    install -D -m 644 nullnet-networkmanager.conf /etc/NetworkManager/conf.d/90-nullnet.conf
else
    rm -f /etc/NetworkManager/conf.d/90-nullnet.conf
fi
if systemctl is-active --quiet NetworkManager; then nmcli general reload conf; fi
if [ -f nullnet-udev.rules ]; then
    install -D -m 644 nullnet-udev.rules /etc/udev/rules.d/90-nullnet.rules
else
    rm -f /etc/udev/rules.d/90-nullnet.rules
fi
udevadm control --reload
