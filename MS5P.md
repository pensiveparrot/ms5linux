# MS5P • peer networking during outages

Protocol design draft 0.1. Experimental. No implementation or interoperability evidence.

## Service model

MS5P provides direct, multi-hop and delay-tolerant communication across independently operated links. Prioritize short messages, status updates and small files. Add live streams and application gateways when a continuous route exists. A disconnected network can still host local names, group boards and shared files. It cannot reach a remote Internet service without a path to that service.

A working analog telephone circuit requires compatible modems, a reachable answering number and permission to dial. Digital phone services may fail without power or upstream connectivity. A cable modem needs a functioning access network and reachable peer or provider-supported local service. A coax socket alone provides no route. Never drive signals directly onto public infrastructure. Use approved interfaces. Show possible call charges and require dial consent.

Example outage drill — town A has a local mesh. A volunteer gateway calls a prearranged modem in town B. B stores a sealed message until a local link to town C returns. C acknowledges receipt. The acknowledgment travels back on the next available route. Without an available bridge, A displays queued status and expiry.

## Layering and ownership

- Kernel AF_MS5P sockets provide datagram, reliable message and stream modes, bounded queues, readiness events, credentials, cancellation and per-user quotas. Expose bind, connect, send, receive and status operations. Keep discovery, dialing, routing and persistent data in a sandboxed service.
- Link adapters expose peer handle, maximum payload, cost, metering, availability and send completion. Support local Ethernet and Wi-Fi, IP datagrams, serial modem links, paired Bluetooth and user-approved gateways. Avoid dependence on an Internet clock, public PKI lookup or central directory.
- Create a local device identity and human-readable fingerprint. Pair using QR, file exchange or out-of-band fingerprint comparison. Bind local contact names to verified identities. Distinguish unverified contacts. Provide revocation, key change warnings and offline recovery.
- Use reviewed standard authenticated channels for adjacent peers and standard end-to-end encrypted envelopes for stored messages. Relays must never require plaintext. Specify the exact standard profiles, identity binding and test vectors before freezing the wire version. Never negotiate plaintext fallback.

## Draft framing

All unsigned integers use network byte order. One datagram contains one frame. Serial streams use a four-byte length prefix followed by exactly that many frame bytes. Reject unsupported versions, inconsistent lengths, unknown mandatory flags and frames above the negotiated limit before allocation.

| Offset | Bytes | Field |
| --- | --- | --- |
| 0 | 4 | ASCII MS5P |
| 4 | 1 | Version, initially 1 |
| 5 | 1 | Message type |
| 6 | 2 | Flags, initially zero |
| 8 | 4 | Payload length excluding header |
| 12 | 16 | Random message ID |
| 28 | 1 | Remaining hops |
| 29 | 1 | Priority class |
| 30 | 2 | Fragment index, zero based |
| 32 | 2 | Fragment count |
| 34 | 4 | Remaining lifetime in seconds |
| 38 | variable | Protected payload |

Message types 1 through 8 represent HELLO, CAPABILITIES, ROUTE, DATA, HOP_ACK, RECEIPT, CANCEL and ERROR. Start with a 1,024-byte maximum payload, 256 fragments, eight hops and 24-hour lifetime. Negotiate smaller payloads for slow links. Cap reassembled size at 256 KiB. Split larger files into independently resumable objects with an authenticated manifest. Reject zero fragment counts and indices outside the declared count.

The next draft must freeze payload schemas, protected field coverage, negotiation, error codes and canonical encodings before independent implementations can interoperate. Keep mutable relay metadata separate from immutable sender and destination bindings. Never accept a relay acknowledgment as recipient proof.

## Delivery state machine

1. Discover opt-in local peers or import a trusted endpoint. Authenticate, exchange capabilities and advertise bounded reachability with expiry. Prefer verified, low-cost routes using delivery history, queue delay and metering. Avoid global contact broadcasts.
2. Persist the sealed envelope and its ID before reporting queued. Select a next hop under user cost, bandwidth and relay policies. Use direct delivery first. Disable third-party forwarding by default.
3. Validate limits, suppress duplicate fragments by sender, message ID and index, decrement hop count and subtract time in custody using monotonic elapsed time. Persist remaining lifetime across restart. If elapsed time is uncertain after reboot, conservatively expire stale traffic.
4. Acknowledge custody only after durable storage. Retry with bounded exponential backoff and jitter. Resume missing fragments after reconnect. Limit parallel copies, reject loops and reserve capacity for local traffic. Drop expired entries first and surface quota failures.
5. Reassemble, authenticate and commit to the destination inbox before issuing a recipient receipt. Deduplicate retries even if the receipt was lost. Show queued, relayed, delivered, expired, cancelled or failed. Cancellation cannot recall copies already forwarded.
6. For streams require an active route, flow control, congestion feedback, ordered delivery and explicit disconnect. Never imply that a queued stream is live. Internet bridging requires separate opt-in and a reachable gateway.

## Operating limits and verification

Bound peer tables, advertisements, incomplete messages, retry traffic, disk use and per-origin rates. Apply fair scheduling across priority classes. Show relay costs, link health and pending bytes. Provide a global offline switch and deletion controls. Explain that relays can observe timing and some routing metadata. Do not present this service as guaranteed emergency communication.

Test two independent implementations against shared binary fixtures. Run direct, three-hop, cyclic, partitioned and delayed paths with DNS and WAN disabled. Inject duplication, loss, reordering, reboot during custody, full disks, clock changes, revoked contacts and exhausted quotas. Require zero duplicate inbox entries, zero false delivery indicators, bounded storage and successful receipt after reconnection before expiry. Repeat over physical modem pairs on an isolated line simulator and a provider-authorized cable network. Publish topology, link conditions, goodput, delay, cost and failure logs.
