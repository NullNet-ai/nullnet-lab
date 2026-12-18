#!/usr/bin/env bash
# Two transient KVM guests on a private NAT network inside one Actions runner.
set -euo pipefail
state=${RUNNER_TEMP:?}/nullnet-e2e
image_dir=/var/lib/libvirt/images/nullnet-e2e
if [[ ${1:-} == stop ]]; then
  if [[ -f $state/owns-network ]]; then
    for n in 1 2; do sudo virsh destroy "nnlab-$n" >/dev/null 2>&1 || true; done
    sudo virsh net-destroy nnlab >/dev/null 2>&1 || true
  fi
  exit 0
fi
workload_image=$(cd "$(dirname "$0")/../src/deploy" && python3 -B -c 'import devmesh; print(devmesh.IMAGE)')
mkdir -m700 "$state"
test -c /dev/kvm || { echo 'The Linux runner needs /dev/kvm' >&2; exit 1; }
sudo systemctl start libvirtd
sudo install -d -m755 "$image_dir"
cat > "$state/net.xml" <<'XML'
<network><name>nnlab</name><forward mode="nat"/><bridge name="virbr-nnlab"/>
<ip address="192.168.194.1" netmask="255.255.255.0"><dhcp>
<range start="192.168.194.10" end="192.168.194.100"/>
<host mac="52:54:00:ab:cd:01" ip="192.168.194.11"/>
<host mac="52:54:00:ab:cd:02" ip="192.168.194.12"/>
</dhcp></ip></network>
XML
sudo virsh net-create "$state/net.xml"
touch "$state/owns-network"
ssh-keygen -q -t ed25519 -N '' -f "$state/identity"
base=https://cloud.debian.org/images/cloud/trixie/latest
image=debian-13-generic-amd64.qcow2
curl --retry 3 -fsSL "$base/$image" -o "$state/$image"
curl --retry 3 -fsSL "$base/SHA512SUMS" -o "$state/sums"
(cd "$state"; awk -v file="$image" '$2 == file || $2 == "*" file || $2 == "./" file {print $1 "  " file}' sums > checksum; test -s checksum; sha512sum -c checksum)
sudo install -m644 "$state/$image" "$image_dir/base.qcow2"
mem=$(awk '/^MemTotal:/{print int($2/1024)}' /proc/meminfo)
guest_mb=$(( (mem - 2048) / 2 ))
packages='[docker.io, docker-cli, docker-compose, curl, iproute2, bpftool, iptables, libnftables1, conntrack, ipset, openvswitch-switch, kmod, procps, udev, iputils-ping, python3]'
disk=12G
max_mb=4096
if [[ ${1:-} == installer ]]; then
  # The wizard must provision its own build and runtime dependencies.
  packages='[docker.io, docker-cli, git, ca-certificates, openssh-client]'
  disk=24G
  max_mb=6144
fi
if (( guest_mb > max_mb )); then guest_mb=$max_mb; fi
(( guest_mb >= 2048 )) || { echo "Insufficient RAM for two workload guests" >&2; exit 1; }
for n in 1 2; do
  cat > "$state/user-data" <<CONFIG
#cloud-config
disable_root: false
ssh_pwauth: false
users:
  - name: root
    ssh_authorized_keys:
      - $(cat "$state/identity.pub")
package_update: true
packages: $packages
runcmd:
  - systemctl enable --now docker
  - docker pull $workload_image
CONFIG
  echo "instance-id: nnlab-$n" > "$state/meta-data"
  echo "local-hostname: nnlab-$n" >> "$state/meta-data"
  cat > "$state/network-config" <<CONFIG
version: 2
ethernets:
  workload:
    match:
      macaddress: "52:54:00:ab:cd:0$n"
    addresses: [192.168.194.1$n/24]
    routes:
      - to: 0.0.0.0/0
        via: 192.168.194.1
    nameservers:
      addresses: [192.168.194.1]
CONFIG
  sudo cloud-localds --network-config="$state/network-config" "$image_dir/seed-$n.iso" "$state/user-data" "$state/meta-data"
  sudo qemu-img create -q -f qcow2 -F qcow2 -b "$image_dir/base.qcow2" "$image_dir/node-$n.qcow2" "$disk"
  sudo virt-install --connect qemu:///system --name "nnlab-$n" --virt-type kvm --os-variant generic --import --transient \
    --memory "$guest_mb" --vcpus 2 --cpu host-passthrough --graphics none --noautoconsole \
    --serial "file,path=/var/log/libvirt/qemu/nnlab-$n-serial.log" \
    --machine q35 --boot uefi --disk "path=$image_dir/node-$n.qcow2,format=qcow2,bus=virtio" \
    --disk "path=$image_dir/seed-$n.iso,format=raw,device=cdrom" \
    --network "network=nnlab,model=virtio,mac=52:54:00:ab:cd:0$n"
done
for n in 1 2; do
  echo "Waiting for SSH on nnlab-$n (192.168.194.1$n)"
  remote=(ssh -o BatchMode=yes -o ConnectTimeout=3 -o StrictHostKeyChecking=accept-new -o UserKnownHostsFile="$state/known_hosts" -i "$state/identity" "root@192.168.194.1$n")
  for i in {1..90}; do
    if "${remote[@]}" true 2>"$state/ssh-$n.err"; then break; fi
    boots=$(sudo grep -ac 'Booting .*Debian GNU/Linux' "/var/log/libvirt/qemu/nnlab-$n-serial.log" || true)
    if (( boots >= 3 || i == 90 )); then
      reason="SSH readiness failed for nnlab-$n (192.168.194.1$n)."
      if (( boots >= 3 )); then
        reason+=" Detected $boots Debian boot attempts before SSH became ready."
      fi
      echo "$reason" >&2
      cat "$state/ssh-$n.err" >&2
      if [[ -n ${GITHUB_STEP_SUMMARY:-} ]]; then
        {
          echo "$reason"
          echo
          sed 's/^/    /' "$state/ssh-$n.err"
        } >> "$GITHUB_STEP_SUMMARY"
      fi
      # Collect the remaining evidence even if one diagnostic is unavailable.
      set +e
      sudo virsh list --all
      ip route get "192.168.194.1$n"
      ip neigh show dev virbr-nnlab
      sudo virsh domiflist "nnlab-$n"
      ip -brief link show master virbr-nnlab
      sudo tail -n 100 "/var/log/libvirt/qemu/nnlab-$n-serial.log"
      sudo journalctl -k -b --no-pager -g 'kvm|KVM|triple fault|hardware error' -n 40
      exit 1
    fi
    sleep 2
  done
  echo "SSH ready on nnlab-$n. Waiting for cloud-init and Docker."
  timeout 15m "${remote[@]}" "cloud-init status --wait && systemctl is-active docker && docker image inspect '$workload_image' >/dev/null"
done
