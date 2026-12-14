#!/usr/bin/env python3
"""Native WireGuard endpoint experiment only: no AWG codec or production routing.

Run only inside the isolated server network namespace. The controller explicitly
selects one fixture client at a time; shared mode is deliberately not a safe
general-purpose multiplexer.
"""
import selectors
import socket
import sys
from contextlib import ExitStack

FRONTS = (("192.0.2.1", 31820), ("198.51.100.1", 31820))
CLIENTS = (("192.0.2.2", 31821), ("198.51.100.2", 31821))
NATIVE = ("127.0.0.1", 51820)
SHARED_PORT = 41000
LANE_PORTS = (41001, 41002)


def udp(stack, address, peer=None):
    sock = stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
    sock.bind(address)
    if peer:
        sock.connect(peer)
    sock.setblocking(False)
    return sock


def run(mode):
    if mode not in ("shared", "separate"):
        raise ValueError("invalid experiment mode")
    with ExitStack() as stack:
        selector = stack.enter_context(selectors.DefaultSelector())
        front = [udp(stack, addr) for addr in FRONTS]
        ports = (SHARED_PORT,) if mode == "shared" else LANE_PORTS
        back = [udp(stack, ("127.0.0.1", port), NATIVE) for port in ports]
        for index, sock in enumerate(front):
            selector.register(sock, selectors.EVENT_READ, ("front", index))
        for index, sock in enumerate(back):
            selector.register(sock, selectors.EVENT_READ, ("back", index))
        selector.register(sys.stdin, selectors.EVENT_READ, ("control", 0))
        active = None
        print("ready", flush=True)
        while True:
            for key, _ in selector.select():
                kind, index = key.data
                if kind == "control":
                    command = sys.stdin.readline().strip()
                    if command == "stop" or not command:
                        return
                    if command not in ("0", "1"):
                        raise ValueError("invalid fixture selection")
                    active = int(command)
                    print("selected", flush=True)
                elif kind == "front":
                    data, source = key.fileobj.recvfrom(65536)
                    if source == CLIENTS[index] and index == active:
                        lane = 0 if mode == "shared" else index
                        if back[lane].send(data) != len(data):
                            raise RuntimeError("short native send")
                else:
                    data = key.fileobj.recv(65536)
                    client = active if mode == "shared" else index
                    if client is not None:
                        if front[client].sendto(data, CLIENTS[client]) != len(data):
                            raise RuntimeError("short client send")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("expected shared or separate")
    run(sys.argv[1])
