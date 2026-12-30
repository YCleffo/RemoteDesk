"""Send a fixed incident event to an operator-configured HTTPS receiver."""
from http.client import HTTPSConnection, HTTPException
import json
import os
from pathlib import Path
import sys
from urllib.parse import urlsplit


def send(unit):
    if unit not in ('remotedesk', 'remotedesk-backup', 'remotedesk-probe'):
        raise ValueError()
    with (Path(os.environ['CREDENTIALS_DIRECTORY']) / 'webhook-url').open('rb') as source:
        raw = source.read(4097)
    url = raw.rstrip(b'\r\n')
    if len(raw) > 4096 or any(c < 33 or c > 126 for c in url):
        raise ValueError()
    endpoint = urlsplit(url.decode('ascii'))
    if endpoint.scheme != 'https' or not endpoint.hostname or endpoint.username is not None or endpoint.fragment:
        raise ValueError()
    path = endpoint.path or '/'
    if endpoint.query:
        path += '?' + endpoint.query
    body = json.dumps({'unit': unit + '.service', 'event': 'failure'})
    client = HTTPSConnection(endpoint.hostname, endpoint.port, timeout=6)
    try:
        client.request('POST', path, body, {'Content-Type': 'application/json'})
        if not 200 <= client.getresponse().status < 300:
            raise ValueError()
    finally:
        client.close()


if __name__ == '__main__':
    try:
        send(sys.argv[1])
    except (OSError, ValueError, HTTPException, LookupError):
        # The URL may contain credentials. Never log it or response details.
        sys.exit('RemoteDesk alert delivery failed')
    print('RemoteDesk alert delivered')
