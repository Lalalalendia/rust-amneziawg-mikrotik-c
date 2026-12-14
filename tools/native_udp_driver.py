"""Process control for the bounded native localhost load probe."""
from contextlib import closing
import csv
import os
from pathlib import Path
import socket
import subprocess
import sys
import time

NS = 1_000_000_000


def spawn(binary, mode, sock, peer, word, size, planned, rate, start, cpu,
          marker=None, stderr=None):
    if peer[0] != "127.0.0.1":
        raise ValueError("native driver only accepts localhost")
    cmd = ["taskset", "-c", str(cpu), str(binary.resolve()), mode,
           str(sock.fileno()), str(peer[1]), str(word), str(size),
           str(planned), str(rate), str(start)]
    if marker is not None:
        if not isinstance(marker, int) or not 0 <= marker <= 255:
            raise ValueError("invalid native payload marker")
        cmd.append(str(marker))
    return subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=stderr, pass_fds=(sock.fileno(),))


def read_result(process, planned, fields):
    output, _ = process.communicate(timeout=6)
    if process.returncode:
        raise RuntimeError(f"native probe exited: {process.returncode}")
    header, separator, bitmap = output.partition(b"\n")
    values = tuple(map(int, header.split()))
    if (not separator or len(values) != fields or len(bitmap) != planned
            or any(b > 1 for b in bitmap)):
        raise ValueError("invalid native result")
    return values, bitmap


def run_native(binary, sender, receiver, destination, source, words, size,
               rate, duration, tx_cpu, rx_cpu, owner_pid, usage):
    planned = rate * duration
    start = time.monotonic_ns() + 200_000_000
    end = start + duration * NS
    children = []
    try:
        children.append(spawn(binary, "receive", receiver, source, words[1],
                              size, planned, rate, start, rx_cpu))
        children.append(spawn(binary, "send", sender, destination, words[0],
                              size, planned, rate, start, tx_cpu))
        time.sleep(max(0, (start - time.monotonic_ns()) / NS))
        owner_start = time.monotonic_ns()
        before, _ = usage(owner_pid)
        time.sleep(max(0, (end - time.monotonic_ns()) / NS))
        after, rss = usage(owner_pid)
        owner_elapsed = time.monotonic_ns() - owner_start
        (attempted, elapsed, cpu_ns), sent = read_result(children[1], planned, 3)
        (tail, receiver_ns), seen = read_result(children[0], planned, 2)
        return (sent, attempted, elapsed, cpu_ns, seen, tail, receiver_ns,
                before, after, rss, owner_elapsed)
    finally:
        for child in children:
            if child.poll() is None:
                child.kill()
            child.communicate(timeout=3)


def selftest(binary):
    cpus = sorted(os.sched_getaffinity(0))
    if len(cpus) < 2:
        raise RuntimeError("two CPUs required for native control")
    with closing(socket.socket(socket.AF_INET, socket.SOCK_DGRAM)) as sender, \
         closing(socket.socket(socket.AF_INET, socket.SOCK_DGRAM)) as receiver:
        sender.bind(("127.0.0.1", 0))
        receiver.bind(("127.0.0.1", 0))
        sent, attempted, elapsed, _, seen, _, _, *_ = run_native(
            binary, sender, receiver, receiver.getsockname(), sender.getsockname(),
            (4, 4), 64, 1000, 1, cpus[0], cpus[1], os.getpid(),
            lambda _: (0, 0),
        )
        assert 900 <= attempted <= 1000 and sum(sent) == attempted
        assert elapsed > 0 and sent == seen
        print("Native direct UDP control: PASS")

def calibrate(binary):
    """Measure direct loopback without attributing driver limits to the adapter."""
    from packet_flow_topology import choose_cpus

    cpus = choose_cpus()
    if len(cpus) < 3:
        raise RuntimeError("three CPUs required for matched direct control")
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(["bytes", "target_pps", "planned", "attempted", "accepted",
                     "received", "loss", "skipped_slots", "elapsed_ns",
                     "sender_cpu_ns", "receiver_cpu_ns", "tail_received"])
    for size in (64, 1400):
        for rate in (200_000, 350_000):
            with closing(socket.socket(socket.AF_INET, socket.SOCK_DGRAM)) as sender, \
                 closing(socket.socket(socket.AF_INET, socket.SOCK_DGRAM)) as receiver:
                sender.bind(("127.0.0.1", 0))
                receiver.bind(("127.0.0.1", 0))
                sent, attempted, elapsed, sender_cpu, seen, tail, receiver_cpu, *_ = run_native(
                    binary, sender, receiver, receiver.getsockname(), sender.getsockname(),
                    (4, 4), size, rate, 2, cpus[0], cpus[2], os.getpid(),
                    lambda _: (0, 0),
                )
                planned = 2 * rate
                accepted, received = sum(sent), sum(seen)
                assert 0 < received <= accepted <= attempted <= planned
                assert not any(b and not a for a, b in zip(sent, seen, strict=True))
                assert elapsed > 0 and tail <= received
                writer.writerow([size, rate, planned, attempted, accepted, received,
                                 accepted - received, planned - attempted, elapsed,
                                 sender_cpu, receiver_cpu, tail])


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[2] == "--calibrate":
        calibrate(Path(sys.argv[1]))
    else:
        selftest(Path(sys.argv[1]))
