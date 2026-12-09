#!/usr/bin/env python3
"""Forwards UDP from a local port to another and drops a share of the packets, to test the loss handling.

    testing/lossy_relay.py 5601 5600 0.03 &     # 3 % loss from :5601 to 127.0.0.1:5600
    testing/stream.sh h264 127.0.0.1 5601
"""
import random
import socket
import sys

listen, target, loss = int(sys.argv[1]), int(sys.argv[2]), float(sys.argv[3])
rx = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
rx.bind(("127.0.0.1", listen))
tx = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
while True:
    data = rx.recv(65536)
    if random.random() >= loss:
        tx.sendto(data, ("127.0.0.1", target))
