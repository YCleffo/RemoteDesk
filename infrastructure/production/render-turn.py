"""Render a private Coturn configuration from a separate secret file."""
import argparse
import ipaddress
import os
from pathlib import Path
import re
from tempfile import NamedTemporaryFile

parser = argparse.ArgumentParser()
parser.add_argument('host')
parser.add_argument('ipv4')
parser.add_argument('secret', type=Path)
parser.add_argument('output', type=Path)
parser.add_argument('--allocations', type=int, default=128)
parser.add_argument('--relay-max-port', type=int, default=49359)
parser.add_argument('--capacity-mbps', type=int, default=512)
args = parser.parse_args()
if not 49160 <= args.relay_max_port <= 65535:
    parser.error('Expected a UDP range ending between 49160 and 65535')
if not 1 <= args.allocations <= args.relay_max_port - 49160 + 1:
    parser.error('Allocation quota must fit the relay UDP port range')
if not 16 <= args.capacity_mbps <= 100000:
    parser.error('Expected a relay budget between 16 and 100000 Mbps')
labels = args.host.split('.')
if len(args.host) > 253 or len(labels) < 2 or not all(
    re.fullmatch(r'[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?', label) for label in labels
):
    parser.error('Expected a DNS name')
ip = ipaddress.IPv4Address(args.ipv4)
if not ip.is_global or ip.is_multicast or ip.is_reserved:
    parser.error('Expected a dedicated public IPv4 address')
with args.secret.open('rb') as source:
    raw = source.read(67)
if not re.fullmatch(rb'[a-f0-9]{64}\r?\n?', raw):
    parser.error('Expected a single 32-byte lowercase hex secret')
template = Path(__file__).with_name('turnserver.conf.template').read_text(encoding='utf8')
config = template.replace('RELAY_HOST', args.host).replace('RELAY_IPV4', str(ip))
config = config.replace('RELAY_MAX_PORT', str(args.relay_max_port))
config = config.replace('ALLOCATION_QUOTA', str(args.allocations))
config = config.replace('CAPACITY_BYTES_PER_SECOND', str(args.capacity_mbps * 125000))
config = config.replace('TURN_SECRET', raw.strip().decode('ascii'))
# Exclusive publication avoids overwriting the live configuration during rotation.
with NamedTemporaryFile(dir=args.output.parent) as private:
    private.write(config.encode('utf8'))
    private.flush()
    os.link(private.name, args.output)
