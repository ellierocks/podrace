# SPDX-License-Identifier: GPL-2.0-or-later
"""The connection between the two games of pair.py, made as bad as asked."""

import heapq
import ipaddress
import random
import socket
import threading
import time


class NatProxy:
    """Two-socket loopback NAT proxy for simulating link blackouts and peer port rebinds."""

    def __init__(self, args, hosts=("127.0.0.1", "127.0.0.1")):
        # hosts[idx] is where the peer of seat `idx` reaches its proxy socket.
        self.latency = float(args.latency) / 1000.0
        self.jitter = float(args.jitter) / 1000.0
        self.jitter_seed = int(args.jitter_seed)
        self.loss = float(args.loss) / 100.0
        self.received = self.dropped = 0
        self.lock = threading.Lock()
        self.blackout = False
        self.mute = None  # The seat whose own packets go nowhere.
        self.closed = False
        self.real_addr = [None, None]
        self.socks = [self._bind(host) for host in hosts]
        self.ports = [s.getsockname()[1] for s in self.socks]
        self.threads = []
        for idx in range(2):
            t = threading.Thread(target=self._loop, args=(idx,), daemon=True)
            t.start()
            self.threads.append(t)

    @staticmethod
    def _bind(host="127.0.0.1"):
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        s.bind((host, 0))
        s.settimeout(0.05)
        return s

    @staticmethod
    def make_jitter_rng(seed, idx):
        return random.Random(2 * seed + idx)

    @staticmethod
    def sample_delay(latency, jitter, rng):
        if jitter <= 0.0:
            return latency
        return max(0.0, latency + rng.uniform(-jitter, jitter))

    def rewrite_signal(self, from_seat, msg):
        """Intercept pc1 signals so only the proxy's loopback port is offered to the peer."""
        sig = msg.get("signal")
        if not isinstance(sig, str):
            return None
        parts = sig.split()
        if len(parts) != 7 or parts[0] != "pc1":
            return None
        if parts[5].lower() != "7f000001":
            return None
        port = int(parts[6])
        with self.lock:
            self.real_addr[from_seat] = ("127.0.0.1", port)
            proxy_port = self.ports[from_seat]
        parts[6] = str(proxy_port)
        return {"signal": " ".join(parts)}

    def rewrite_remote(self, from_seat, msg, game_host, proxy_host):
        """Like rewrite_signal, for games on two machines. Drops STUN offers, which would go around."""
        parts = msg["signal"].split()
        if len(parts) != 7 or parts[0] != "pc1" or ipaddress.ip_address(int(parts[5], 16)).is_global:
            return None
        with self.lock:
            self.real_addr[from_seat] = (game_host, int(parts[6]))
        parts[5] = f"{int(ipaddress.ip_address(proxy_host)):08x}"
        parts[6] = str(self.ports[from_seat])
        return {"signal": " ".join(parts)}

    def rebind_seat(self, seat):
        """Simulate a NAT port rebind for `seat`: close its proxy port and bind a new one."""
        with self.lock:
            old_sock = self.socks[seat]
            old_port = self.ports[seat]
            new_sock = self._bind()
            while new_sock.getsockname()[1] == old_port:
                alt = self._bind()
                new_sock.close()
                new_sock = alt
            self.socks[seat] = new_sock
            self.ports[seat] = new_sock.getsockname()[1]
            old_sock.close()
            return old_port, self.ports[seat]

    def _loop(self, idx):
        # socks[idx] represents seat `idx` as seen by peer `1 - idx`.
        pending = []
        seq = 0
        loss_rng = random.Random(170 + idx)
        jitter_rng = self.make_jitter_rng(self.jitter_seed, idx)
        while not self.closed:
            with self.lock:
                sock = self.socks[idx]
                if self.blackout:
                    pending.clear()
                target = self.real_addr[idx]
                out_sock = self.socks[1 - idx]
            now = time.monotonic()
            while pending and pending[0][0] <= now:
                _, _, data = heapq.heappop(pending)
                if target:
                    try:
                        out_sock.sendto(data, target)
                    except OSError:
                        pass
            if pending:
                wait = pending[0][0] - time.monotonic()
                if wait <= 0.0:
                    continue
                timeout = min(wait, 0.05)
            else:
                timeout = 0.05
            try:
                # Wake up for the next delivery even if both games are waiting.
                sock.settimeout(timeout)
                data, _ = sock.recvfrom(2048)
            except OSError:
                continue
            recv_at = time.monotonic()
            with self.lock:
                if self.blackout or self.closed:
                    continue
                self.received += 1
                if self.mute is not None and idx == 1 - self.mute:
                    self.dropped += 1
                    continue
                if loss_rng.random() < self.loss:
                    self.dropped += 1
                    continue
                delay = self.sample_delay(self.latency, self.jitter, jitter_rng)
            heapq.heappush(pending, (recv_at + delay, seq, data))
            seq += 1

    def close(self):
        self.closed = True
        with self.lock:
            for s in self.socks:
                try:
                    s.close()
                except OSError:
                    pass
        for t in self.threads:
            t.join(timeout=0.5)


def needs_net_proxy(args):
    return bool(args.latency or args.jitter or args.loss or args.latency_change)
