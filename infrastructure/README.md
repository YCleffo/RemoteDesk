# Infrastructure

The root Compose file runs local PostgreSQL 18 with persistent storage
and the Go API on host loopback. Database credentials are generated
locally and the database port is not published.

The network lab in network/compose.yaml runs a separate internal
Docker network with Coturn and the Pion netprobe. It has no published
ports, uses temporary authenticated TURN credentials, and generates
a private lab CA and server certificate for TURN/TLS on container port 443.
The test runner removes the key and CA volumes when finished.

See [development](../docs/DEVELOPMENT.md) and [network](../docs/NETWORK.md).
Neither configuration is intended for public production deployment.
