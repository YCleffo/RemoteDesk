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
args = parser.parse_args()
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
config = config.replace('TURN_SECRET', raw.strip().decode('ascii'))
# Exclusive publication avoids overwriting the live configuration during rotation.
with NamedTemporaryFile(dir=args.output.parent) as private:
    private.write(config.encode('utf8'))
    private.flush()
    os.link(private.name, args.output)
