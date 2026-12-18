#!/usr/bin/env bash
# Run only inside the disposable hosted lab. Never use controller credentials.
set -euo pipefail
state=${RUNNER_TEMP:?}/nullnet-e2e
manager=192.168.194.11
worker=192.168.194.12
[[ ${NULLNET_SHA:?} =~ ^[0-9a-f]{40}$ ]] || { echo "Expected a full Nullnet commit SHA" >&2; exit 1; }

guest() {
  local host=$1
  shift
  ssh -i "$state/identity" -o BatchMode=yes -o StrictHostKeyChecking=yes \
    -o UserKnownHostsFile="$state/known_hosts" -o ConnectTimeout=10 "root@$host" "$@"
}

prepare() {
  echo "Nullnet commit: $NULLNET_SHA" >> "$GITHUB_STEP_SUMMARY"
  echo "Lab commit: $(git rev-parse HEAD)" >> "$GITHUB_STEP_SUMMARY"
  sudo apt-get update -qq
  sudo apt-get install -y --no-install-recommends qemu-system-x86 qemu-utils ovmf libvirt-daemon-system libvirt-clients virtinst cloud-image-utils dnsmasq-base genisoimage
  bash scripts/hosted-nodes.sh installer

  guest "$manager" bash -se -- "$NULLNET_SHA" <<'MANAGER'
git clone -q --no-checkout https://github.com/NullNet-ai/nullnet.git /root/nullnet
cd /root/nullnet
git checkout -q --detach "$1"
test -x ./setup.sh
mkdir -p /etc/systemd/system/nullnet-server.service.d
echo -e '[Service]\nEnvironment=IPINFO_DISABLED=true' > /etc/systemd/system/nullnet-server.service.d/lab.conf
ssh-keygen -q -t ed25519 -N '' -f /root/.ssh/id_ed25519
MANAGER
  guest "$manager" cat /root/.ssh/id_ed25519.pub | guest "$worker" 'cat >> /root/.ssh/authorized_keys'
  guest "$worker" cat /etc/ssh/ssh_host_ed25519_key.pub |
    guest "$manager" "sed 's/^/$worker /' >> /root/.ssh/known_hosts"
  guest "$worker" test ! -e /root/nullnet
  guest "$manager" "ssh -o BatchMode=yes -o StrictHostKeyChecking=yes root@$worker true"

  guest "$manager" "docker swarm init --advertise-addr $manager >/dev/null"
  guest "$manager" docker swarm join-token -q worker |
    guest "$worker" "read -r token && docker swarm join --token \"\$token\" $manager:2377"
  local image host
  image=$(cd src/deploy && python3 -B -c 'import devmesh; print(devmesh.IMAGE)')
  guest "$manager" "timeout 2m docker service create --detach=false --no-resolve-image --name fixture --mode global '$image' python -m http.server 8001"
  for host in "$manager" "$worker"; do
    guest "$host" 'docker ps -q --filter label=com.docker.swarm.service.name=fixture' > "$state/$host.task"
    test -s "$state/$host.task"
  done
}

snapshot() {
  local host
  for host in "$manager" "$worker"; do
    guest "$host" bash -se -- "$host" "$manager" "$NULLNET_SHA" <<'CHECK'
cd /root/nullnet
test "$(git rev-parse HEAD)" = "$3"
git diff --quiet HEAD --
roles=(client)
gateway=false
if [[ $1 == "$2" ]]; then
  roles+=(proxy server)
  gateway=true
  cmp ca-cert.pem members/nullnet-server/grpc-tls/ca-cert.pem
  curl -kfSs --max-time 5 https://127.0.0.1:8080/api/health | grep -q '"status":"ok"'
  journalctl -u nullnet-server --no-pager -g 'enrichment disabled by IPINFO_DISABLED' -n1 | grep -q IPINFO_DISABLED
  test "$(docker node ls --format '{{.Status}}' | grep -cx Ready)" = 2
fi
read -r pid actual < /run/nullnet-client/ready
test "$actual" = "$gateway"
test "$pid" = "$(systemctl show nullnet-client -p MainPID --value)"
sha256sum ca-cert.pem
for role in "${roles[@]}"; do
  systemctl is-active --quiet "nullnet-$role"
  systemctl show "nullnet-$role" -p InvocationID
  sha256sum "members/nullnet-$role/.env"
done
CHECK
    guest "$host" 'docker ps -q --filter label=com.docker.swarm.service.name=fixture' | cmp - "$state/$host.task"
  done
  guest "$manager" cat /root/nullnet/ca-cert.pem > "$state/manager-ca.pem"
  guest "$worker" cat /root/nullnet/ca-cert.pem | cmp - "$state/manager-ca.pem"
}

case ${1:-} in
  prepare) prepare ;;
  install)
    # Interrupt only the manager-to-worker SSH connection during the readiness window.
    guest "$worker" "systemd-run --unit=installer-disconnect bash -ec '
      until test -s /run/nullnet-client/ready; do sleep 0.2; done
      ss -K dst $manager sport = :22'"
    # Manager, additional client, default proxy, custom control port, then seven defaults.
    printf '%s\n' "$manager" "$worker" '' 52109 '' '' '' '' '' '' '' |
      guest "$manager" 'cd /root/nullnet && ./setup.sh' 2>&1 | tee "$state/install.log"
    grep -Fq "Running verify on $worker" "$state/install.log"
    grep -Fq '=== NULLNET SETUP SUCCESS ===' "$state/install.log"
    grep -Fq "Control TLS verified: $manager:52109" "$state/install.log"
    snapshot > "$state/before"
    echo "PASS · Manager setup, SSH recovery and two-node readiness" >> "$GITHUB_STEP_SUMMARY"
    ;;
  retry)
    printf '%s\n' "$worker" | guest "$manager" 'cd /root/nullnet && ./setup.sh' 2>&1 | tee "$state/retry.log"
    grep -Fq '=== NULLNET SETUP SUCCESS ===' "$state/retry.log"
    snapshot > "$state/after"
    cmp "$state/before" "$state/after"
    echo "PASS · Rerun preserved configuration, CA, service processes and Swarm tasks" >> "$GITHUB_STEP_SUMMARY"
    ;;
  *) echo "Usage: $0 prepare|install|retry" >&2; exit 2 ;;
esac
