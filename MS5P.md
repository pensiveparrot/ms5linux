# MS5P • peer networking during outages

Protocol design draft 0.1. Experimental. Rust and Python framing prototypes share test vectors. A host-only simulation exercises durable custody of fragmented messages. Guest sockets, authenticated transport, persistent guest custody and network interoperability remain open.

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

### Framing prototype

Run `python tools/test_ms5p.py` with the development toolchain. The [freestanding Rust library](protocol/ms5p/lib.rs) uses caller-owned buffers and borrowed payloads. The [Python reference](tools/ms5p.py) uses a separate network-order struct definition. Both are tested on the development host. The [guest inspector](BOOT.md#inspect-an-ms5p-frame) compiles the same Rust decoder into a native ring-3 application. The Python reference, queue and route simulator stay on the host.

The current test profile counts only protected payload bytes against a negotiated limit of 1 through 1024. The largest datagram is 1062 bytes. Serial adds a four-byte unsigned big-endian length counting the header and payload, for a maximum of 1066 bytes on the stream. The framing layer permits empty payloads and preserves the priority byte. Type-specific validation is pending. Reject every nonzero flag, unknown type, invalid fragment range, zero lifetime and values above the draft limits.

For serial input, keep an incomplete record and retry with more bytes. The Rust parser returns the untouched suffix after one record. The Python reader consumes one record from a blocking stream and raises EOFError on truncation. Discard the stream on framing errors. Both check the prefix before waiting for a header and check the header before waiting for a payload. Never use an unverified length to size a receive buffer.

The [guest relay preview](BOOT.md#preview-an-ms5p-relay) runs the same Rust helper on a private capture and reports remaining hops, lifetime and encoded lengths. The elapsed time and outgoing limit come from the user. The Rust relay helper accepts a monotonic custody duration. It charges fractional seconds as whole seconds, decrements hops and refuses expiry or an oversized outgoing fragment. A frame with zero remaining hops can be parsed for local handling. A relay must check the outgoing limit before accepting custody. The prototype cannot re-fragment protected data.

For DATA, each in-memory assembly has one caller-supplied sender key, one message ID and up to 256 borrowed payloads. The caller must verify sender identity and enforce per-peer quotas. Matching retries leave the original bytes and deadline intact. Reject conflicting payloads at the same index. Newly accepted fragments can shorten the deadline. Use one monotonic clock for all calls and discard incomplete assemblies on restart. Only a complete, unexpired set can be copied in order into the output buffer. The result still needs authentication before inbox use. No state here establishes custody or delivery.

### Shared framing vectors

These synthetic byte strings test framing only. The payloads have no cryptographic or receipt semantics. Spaces separate fields.

- [DATA datagram](protocol/ms5p/data.bin), fragment 255 of 256 with eight remaining hops and 86400 seconds.

~~~text
4d533550 01 04 0000 00000005 00112233445566778899aabbccddeeff 08 02 00ff 0100 00015180 00ff804d35
~~~

- [Serial RECEIPT](protocol/ms5p/receipt.serial), a 40-byte frame after its prefix with one second remaining and zero hops.

~~~text
00000028 4d533550 01 06 0000 00000002 ffeeddccbbaa99887766554433221100 00 01 0000 0001 00000001 dead
~~~

## Delivery state machine

1. Discover opt-in local peers or import a trusted endpoint. Authenticate, exchange capabilities and advertise bounded reachability with expiry. Prefer verified, low-cost routes using delivery history, queue delay and metering. Avoid global contact broadcasts.
2. Persist the sealed envelope and its ID before reporting queued. Select a next hop under user cost, bandwidth and relay policies. Use direct delivery first. Disable third-party forwarding by default.
3. Validate limits, suppress duplicate fragments by sender, message ID and index, decrement hop count and subtract time in custody using monotonic elapsed time. Persist remaining lifetime across restart. If elapsed time is uncertain after reboot, conservatively expire stale traffic.
4. Acknowledge custody only after durable storage. Retry with bounded exponential backoff and jitter. Resume missing fragments after reconnect. Limit parallel copies, reject loops and reserve capacity for local traffic. Drop expired entries first and surface quota failures.
5. Reassemble, authenticate and commit to the destination inbox before issuing a recipient receipt. Deduplicate retries even if the receipt was lost. Show queued, relayed, delivered, expired, cancelled or failed. Cancellation cannot recall copies already forwarded.
6. For streams require an active route, flow control, congestion feedback, ordered delivery and explicit disconnect. Never imply that a queued stream is live. Internet bridging requires separate opt-in and a reachable gateway.

## Three-node outage drill

Run `python tools/ms5p_outage.py` to exercise the [R05 outage scenario](REMEDIATIONS.md#r05--ms5p-cannot-create-a-missing-physical-link) on the host. The command prints a JSON timeline. It uses temporary SQLite stores and length-prefixed serial DATA records over local process pipes. No DNS, Internet, phone, cable or modem access is required.

~~~powershell
python tools/ms5p_outage.py --outage-seconds 30 --fragment-bytes 256
~~~

Each trial queues three equal-sized synthetic fragments at A with all paths unavailable. The drill separately checks unavailable phone and cable routes. At second 1, A transfers the message to B for later forwarding to C. C is offline. Two relay processes exit abruptly during this handoff.

1. The first process commits fragments 0 and 1 and exits without closing the database. At `partial_recovered`, only index 2 should be missing. A must remain queued and B must have no custody notice.
2. The next process commits fragment 2 and exits before returning its notice. The harness reopens B and retrieves the committed notice. A acknowledges custody and goes offline. At `relay_reopened`, A should report relayed and B should report queued.

- In `delivery`, B forwards to C when the link returns. The recipient process exits after committing the inbox entry and before returning the first receipt. One second later B retries one DATA fragment and recovers the same receipt. A receives that receipt one further second later. The inbox must contain one matching message throughout recovery.
- In `expiry`, the message expires exactly when the link returns. B must send nothing to C. Both pending copies must expire.

The outage lasts 1 to 86396 simulated seconds, leaving room for handoff, retry and confirmation within the 24-hour limit. Each fragment carries 1 to 1024 payload bytes. The default five-second outage and 128-byte fragments produce 384 delivered bytes at second 6 and confirmation at second 8.

Each trial reports actual child exits in `relay_process_exits` and `recipient_process_exits`. Expect two relay exits in both trials and one recipient exit only in the delivery trial. The monotonic clock is simulated, so process startup and recovery take no simulated time. The drill tests abrupt host process termination. It does not exercise power loss, guest reboot or a live transport.

`last_contact_seconds` records the latest successful simulated exchange on each link since the trial began. Goodput divides unique delivered payload bytes by simulated seconds from enqueue to inbox commit. Serial DATA totals include the 38-byte header, four-byte length prefix and retries. Notices are synthetic events without wire bytes. Each DATA reservation costs one synthetic unit. These measurements describe the scenario only. Physical links still need separate qualification.

## Offline custody simulation

Run `python tools/test_ms5p_store.py -v` from the repository root for the [R05 outage drill](REMEDIATIONS.md#r05--ms5p-cannot-create-a-missing-physical-link). The [host model](tools/ms5p_store.py) uses a separate temporary SQLite database for each simulated node through Python's standard library. The tests exchange synthetic messages in memory. They open no network connections. SQLite stays on the development host.

The model accepts up to 256 DATA frames per message with up to 1024 opaque payload bytes each. The harness supplies trusted origin, destination and notice issuer handles. Notices are test events with no wire representation. The model performs no authentication, encryption or key management. Use synthetic data only.

- A local enqueue returns after commit. A relay accepts custody only with explicit relay consent. Each store uses an immediate transaction and full synchronization before returning a custody notice or receipt.
- Pending keys survive a process restart. A retry subtracts elapsed monotonic time rounded up to seconds and spends one hop from the stored copy. A duplicate cannot reset the deadline. The harness supplies a clock epoch shared across processes on the same boot. Change it whenever continuity is uncertain. Reopening with a different epoch expires pending traffic. Backward time within an epoch blocks forwarding.
- The inbox key is the origin and 16-byte message ID. Matching retries return the same receipt. Conflicting destinations, priorities or payloads fail. A custody notice advances the sender to `relayed`. Only a matching simulated recipient receipt advances it to `delivered`. A relay can return the committed receipt after reconnection.
- Default limits are 256 messages per node and 64 per origin, including incomplete sets. Each message can occupy up to 256 KiB of payload plus headers and database overhead. One slot is reserved for local traffic. Expired rows are reclaimed on admission. A full queue rejects new traffic without acknowledging custody. Cancellation stops local retries. Remote messages leave a short replay history when deleted.

### Shared custody quotas

The host simulator stores message limits in the node database. All connections use the same policy, including connections opened before a change. On creation or first migration from versions 1 through 9, pass `capacity` and `per_origin` to `Store` to keep custom limits. Older databases did not record them. Omitted values start at 256 and 64 respectively.

On later opens, omit both arguments to inherit the stored limits. Explicit values must match. Call `store.set_quotas(capacity=128, per_origin=32)` to change both atomically. Both must be integers with `1 <= per_origin <= capacity <= 4096`. A lower limit can leave usage above capacity. Existing messages remain available, and completing a partial message requires no new slot. Limits apply when admitting new message IDs.

The delivery report includes a `quotas` object with the two limits and the following counts.

- `used` includes every retained message except expired records. Delivered, cancelled and inbox records still occupy slots until forgotten.
- `reclaimable` counts expired records that a new admission can remove.
- `local_available` counts slots available to new local messages after applying the local origin limit.
- `remote_pool` counts slots shared by remote origins after reserving one local slot if none is occupied locally. Individual origin limits and rate checks still apply.

These counts overlap. They describe the same space at the report tick and do not reserve it.

### Delivery status snapshot

Run `python tools/ms5p_store.py PATH_TO_DATABASE` on an existing version 10 simulation database. This read-only command prints JSON at the last committed simulator tick (`as_of_ns` in the named clock epoch). It cannot advance expiry, migrate an older database or create a missing one. For a fresh report inside the simulator, call `store.delivery_report()` to advance expiry using that store's clock. Neither operation reserves a transmission.

The report includes the local offline switch and one entry per retained message in insertion order. Each entry shows the origin, destination, hexadecimal message ID, state, received and total fragment counts and remaining lifetime in nanoseconds. An expired message has zero remaining time. Inbox, cancelled and delivered entries have no forwarding deadline and report `null`. The report omits payloads but includes contact metadata. Use synthetic test identities only.

`last_notice` records the issuer, kind and age in nanoseconds of the last accepted custody notice or recipient receipt. A forwarded receipt names the destination as issuer. It does not imply direct contact or current reachability. No accepted notice means `null`. A clock epoch change makes the notice age unknown. Terminal messages ignore late notices. Removing a message removes its notice.

### Replay after deletion

When the host deletes a remote inbox entry or other terminal record, or reclaims an expired remote message, the same transaction records its origin, message ID, deletion tick and insertion order. The history contains no payload or destination. If recording fails, deletion rolls back. Local messages remain outside this history.

A late fragment matching a retained origin and ID returns `None` without restoring any bytes, spending an admission token or issuing a notice. This also applies to changed payloads and different fragment indices. A sender that missed the original receipt can therefore expire without confirmation after the recipient deletes the message.

The prototype keeps the most recent 4096 remote deletions per store for up to 24 hours of continuous monotonic time. The oldest entry leaves first under pressure. Timed cleanup runs during store operations and retries do not extend the window. A new clock epoch restarts the hold for retained IDs because elapsed time is unknown. After eviction or expiry a repeated ID can be admitted again. The harness trusts origin handles and provides no authenticated replay protection.

### Per-origin admission rates

The host model gives each remote origin a token bucket shared across destinations and database connections. It holds 256 fragments so a full 256 KiB message can arrive at once. One token returns every 62.5 ms (16 per second). These are experimental host defaults. Local submissions still obey message quotas.

Only a newly committed fragment costs a token. Matching retries can recover a lost notice even at zero tokens. Rejection raises `RateLimited` with a positive `retry_after_ns` estimate and leaves the message unchanged. Other traffic can consume the next token before the caller retries. This limits storage admissions. Duplicate requests and invalid input can still consume processing time.

The database retains up to 4096 origin handles and their full-refill times independently of message deletion. The next successful remote fragment admission prunes fully refilled rows. At capacity, a new origin must wait for the earliest refill. A process restart preserves the limits in the same clock epoch. Changing epochs clears them along with expiring pending traffic.

### Queue a complete local message

In the host simulator, supply opaque synthetic bytes and a fresh 16-byte message ID. Choose the smallest payload limit needed on the intended path. This example queues a seven-byte message in an open store for node A.

~~~python
mid = bytes(range(16))
state = a.enqueue("C", mid, b"abcdefg", limit=3, hops=2, priority=1, lifetime=60)
~~~

A new submission returns `queued` after all three frames commit, even with the offline switch on. The defaults are 1024 bytes per fragment, eight hops, priority zero and 86400 seconds. The sender allows 1 through 256 fragments, including one frame for an empty object. The maximum object size is 256 times the chosen limit. The [guest planner](BOOT.md#plan-an-ms5p-message) estimates the encoded sizes of small text examples.

The queue holds one message slot and one expiry deadline for the whole object. Exact retries against a retained ID return the current state without refreshing expiry or attempts. A different destination or different encoded frames under that ID cause a conflict. A partially imported message cannot be overwritten. Use fresh IDs after deletion. Relays still forward existing frames intact and require a compatible outgoing link.

### Resuming a fragmented message

Submit one frame at a time with `accept(message)`. An incomplete set has state `partial`. The store commits each index separately so the harness can reopen the database and ask `missing(origin, mid)` for the absent indices. This is a local query. No missing-index wire format is defined. The harness can request a specific retry from the sender with `outgoing(origin, mid, limit, index=i)`. The normal retry deadline still applies.

The first fragment fixes the origin, message ID, destination, priority and count. Repeating an index with different payload bytes fails. Each new index can shorten the expiry of the whole set. Duplicate retries cannot extend it. Expiry and cancellation prevent late fragments from completing a retained set. Deleting the message also deletes its fragments.

A partial set occupies one quota slot and cannot be forwarded or acknowledged. The transaction storing the final missing index also moves the message to the send queue or inbox. Only then can the model issue a custody notice or recipient receipt. Each inbox entry exposes the complete opaque bytes in index order through `payload`. A retry after a lost receipt returns the same receipt without inserting another inbox entry.

### Relay payload limit

Set `b.set_relay_limit(128)` on a simulated relay B that can forward at most 128 payload bytes per DATA fragment. The setting accepts integers from 1 through 1024, defaults to 1024 and persists across connections, restarts and clock epochs. Read it in `b.delivery_report()["relay_limit"]`. It applies to third-party traffic only. Relay permission is still required. Each actual outgoing path must also fit the complete message.

- With `contact=b`, preview reports `peer_relay_limit` for an online intermediate hop. Preview and dispatch skip messages whose largest fragment exceeds it, including fragments waiting for retry. If no other eligible work exists, an oversized message can yield `peer_relay_payload_limit`. This check spends no attempt, bandwidth or route budget.
- B rechecks incoming data and previously stored parts under its own lock. An oversized set raises `ValueError` before admitting another fragment or acknowledging new custody. A limit change after reservation can still cause rejection. The original attempt remains charged.
- Reducing the limit pauses forwarding of already accepted oversized messages. They retain their original expiry and custody notices. Routed selection can report `relay_payload_limit`. Raise the ceiling to resume when a compatible link becomes available. Local submissions and final inbox delivery remain independent of this setting.

The harness supplies this conservative limit. Real link negotiation remains open. Relays never split received fragments.

### Retry scheduling in the host simulation

The harness supplies a reachable destination and the outgoing payload limit. Call `next_outgoing(destination, limit)` to reserve one eligible frame. The scheduler skips the entire message if any fragment exceeds the outgoing payload limit. It charges no attempt in that case. Each fragment has its own retry deadline. It rotates across available priority bytes in ascending order with wraparound, separately for each destination. Within a class, the oldest eligible deadline goes first, then insertion order. This is a test policy pending the final priority definitions.

Both scheduled and explicitly selected transmissions commit a retry deadline before returning bytes. The first delay is uniformly sampled between 0.5 and 1 second. Each subsequent window doubles up to a maximum window of 150 to 300 seconds. A crash after reservation can delay an unsent frame until its deadline. A failed transaction leaves the frame eligible. These reservations imply neither transmission nor delivery. Restarting a process in the same clock epoch preserves deadlines, attempt counts and the priority rotation. The store migrates versions 1 through 9 to version 10 in one transaction. Version 9 preserves the relay payload limit. Earlier versions start at 1024 bytes. Version 8 preserves confirmations and earlier versions retain message states without invented notice history. Version 7 preserves outgoing bandwidth credit. Version 6 retains cumulative spending and its ceiling. Versions 5 and 6 retain retired IDs. Earlier versions start with empty replay history. Version 4 retains admission limits already in use. Older versions start with full buckets. Version 3 retains partial assemblies and retry state. Each version 1 or 2 message becomes a single fragment. Version 1 messages retain their expiry. Version 2 additionally preserves retry deadlines, attempt counts, offline mode and priority rotation.

`set_offline(True)` persists across connections and restarts. It stops new outgoing reservations, remote admission and notice exchange. It cannot retract bytes already handed to a caller. Local queueing, inbox reads, cancellation and expiry continue. `pending()` returns each eligible message key once. `queue_status()` counts all queued and relayed records including those waiting for retry, and reports frame bytes including headers but excluding serial prefixes and database overhead.

The harness still drives contact order and polls for work. Link discovery, physical link rate enforcement, authenticated receipts, missing-index exchange on the wire, physical storage failure and actual modem or cable operation still need qualification.

### Outgoing bandwidth

Call `store.set_bandwidth(512)` to allow 512 encoded DATA bytes per second across all destinations, including relayed frames and retries. The rate must be an integer from 1 through 2^31 − 1. Call `store.bandwidth()` to see `bytes_per_second`, `capacity` and whole bytes `available`. New and upgraded stores default to unlimited and report `None`. Use `store.set_bandwidth(None)` to remove the limit.

A token bucket starts full. Capacity is one second of traffic or one maximum frame (1,062 bytes), whichever is larger. A reservation spends the 38-byte header plus payload. For example, at 512 bytes per second a full-size frame drains the bucket and a 90-byte payload fits again after 250 ms. Serial prefixes, control messages and physical link overhead are outside this simulation.

The database records fractional credit at each reservation or rate change. Refill uses elapsed monotonic time, including offline time, up to capacity. Changing the rate preserves existing credit up to the new capacity. Reopening in the same clock epoch preserves refill timing. An uncertain clock epoch preserves only the last committed credit and restarts timing.

`pending()` lists messages with at least one due frame that fits. `outgoing`, `next_outgoing` and `dispatch` share the same bucket. A smaller eligible fragment can proceed while a larger one waits. When only bandwidth blocks a due frame, `dispatch` reports `bandwidth_limited` and the lower-level calls return `None`. A failed reservation spends no credit and leaves retry and spending counters unchanged. A lost transfer after commit consumes credit.

### Preview a simulated route

Use `preview` from `tools/ms5p_routes.py` to check a local queue against a synthetic route snapshot. For a store with a queued message to D, the harness can supply a direct cable advertisement valid for five seconds.

~~~python
from ms5p_routes import Route, preview
from ms5p_store import SECOND

route = Route(("D",), store.clock() + 5*SECOND, medium="cable",
              available=True, verified=True)
report = preview(store, "D", (route,))
print(report["status"], report["projected"])
~~~

The JSON-compatible report separates three questions.

- **What is advertised?** `advertised_paths` counts available, unexpired candidates ending at the destination. Each matching entry in `routes` shows its path, medium, cost and policy result, including `no_path` for unavailable or expired entries.
- **What is permitted?** `permitted_paths` counts candidates that pass trust, loop, consent and spending checks. This count remains visible when the local offline switch is on. A permitted path may still be unsuitable for a particular message.
- **What could be sent now?** `status` is `ready` when the local scheduler finds an eligible fragment. Then `projected` includes its origin, ID, index, encoded byte count, route, cost and remaining budget after one reservation. Otherwise it is null and the status gives a reason such as `offline`, `no_due_frame` or `bandwidth_limited`.

By default, preview reads one local database snapshot at `as_of_ns`. It checks the current clock without saving a tick, changing expiry state, rotating priorities or spending credit. It omits payloads and never queries the next hop. Advertisements cannot confirm current peer connectivity. A later dispatch rechecks all constraints and can choose another fragment after consulting a peer's partial inventory.

### Preview a resumed transfer

Pass a simulated next hop explicitly to account for fragments it already holds. For a message to D via relay B, use A's store as `a` and B's reopened store as `b`.

~~~python
from ms5p_routes import Policy, Route, preview
from ms5p_store import SECOND

route = Route(("B", "D"), a.clock() + 5*SECOND, available=True, verified=True)
report = preview(a, "D", (route,), Policy(allow_relays=True), contact=b)
print(report["status"], report["projected"])
~~~

Only routes starting at B participate. The sender checks permission and funds before inspecting B. An offline sender, an unapproved phone call or a disabled relay prevents the peer query. The report can return `peer_offline`, `fragment_conflict` or `no_due_frame` if no suitable fragment is ready.

With an explicit contact, preview and dispatch also check the peer's [shared custody quotas](#shared-custody-quotas). A new message can be blocked by `peer_quota_full` when no remote slot is available, or `peer_origin_quota_full` when this origin has reached its limit across destinations. The selector skips blocked messages and looks for another eligible fragment. Skipping a message consumes no retry attempt, route budget or bandwidth.

An expired record makes space for a different ID. A retry of the same origin and ID returns `peer_expired` while that record remains. After deletion or reclamation, an entry in the peer's [replay history](#replay-after-deletion) returns `peer_retired` until eviction or the end of its retention window. Both checks use the peer's clock. Another peer can still accept the message.

For an active ID, a different destination, fragment count or priority returns `fragment_conflict`, including when the peer already has the complete object. The selector skips these blocked messages without spending an attempt, bandwidth or route credit. It can choose other work. The report omits blocked IDs and does not establish delivery or compare payloads. The receiver still validates arriving fragments.

A matching partial message already occupies a slot. A completed message can still return a lost notice when the peer is full. Preview treats expired slots as reclaimable without modifying the peer. The snapshot reserves no storage. A competing admission or policy change can still cause refusal after dispatch. Without an explicit contact, routing has no peer quota information.

With `contact=`, preview and dispatch also check [per-origin admission rates](#per-origin-admission-rates) before reserving a transfer. A missing fragment needs a token even when the peer already has part of the message. A probe for a completed message can recover a lost notice without another token. The selector tries other eligible origins first.

If rate limits block all otherwise eligible work, both operations return `peer_rate_limited`. Read `report["retry_after_ns"]` from preview or `decision.retry_after_ns` from dispatch for the shortest estimated wait in nanoseconds. This delay includes waiting for an origin table slot when necessary. No retry, bandwidth or route credit is spent. The receiver checks admission again when the fragment arrives. Other transfers can consume credit in the meantime.

On `ready`, `projected.index` is the zero-based fragment selected for the next attempt. `peer_partial_parts` counts indices in the peer's matching, unexpired partial set and `total_parts` gives the message's fragment count. For example, if B holds fragments 0 and 2 of 3, the projection selects 1 when it is due. Zero partial parts can also mean the peer has already completed the message. Dispatch may retry a fragment to recover a lost receipt.

The preview reads each store separately and rechecks the sender after the peer snapshot. Neither database changes. The result reserves no funds and gives no delivery guarantee. A later dispatch checks both stores again.

### Simulated route selection

Run `python tools/test_ms5p_routes.py -v` for the [host route selector](tools/ms5p_routes.py). The harness supplies up to 64 candidate routes per decision. Each path lists the next peer through the destination and excludes the local node. The harness also supplies the first link type, availability, verification status, expiry on the local monotonic clock, and path metrics. The model performs no discovery, calls, billing or network I/O.

Call `dispatch(store, destination, routes, policy)` to consider one due fragment. The selector rejects unavailable, expired, unverified or revoked paths, repeated nodes and returns to the local node or message origin. These checks cannot detect every loop across changing advertisements. By default the policy permits only free, unmetered direct routes. A relay path requires explicit permission. A simulated phone link additionally requires consent for the exact next peer. `Policy.max_cost` caps each attempt in synthetic units. A separate [route budget](#cumulative-route-budget) caps reservations across the node.

For each scheduled message, prefer an eligible direct path. Then rank by lower cost, unmetered service, higher historical delivery percentage, lower queue delay and fewer hops. Resolve remaining ties deterministically. Require every fragment to fit the advertised payload and hop limits, including fragments waiting for retry. Keep an oversized message queued for a compatible path until expiry. The selector never splits protected data. A relay can hold a message during a partition without a known outgoing path.

The result includes the selected route and frame on `reserved`. This commits the retry deadline without claiming transmission or custody. Other results explain a block such as `offline`, `no_path`, `dial_consent_required`, `payload_limit` or `hop_limit`. A blocked message consumes no attempt and does not prevent other eligible messages from using a contact. The harness remains responsible for passing the frame to the selected peer and returning any verified notices.

### Resume a simulated contact

Pass the next hop's open store as `contact` to select a due fragment the peer still needs. For example, after reopening relay B, use the following call on node A for a route to D through B.

```python
decision = dispatch(a, "D", routes, policy, contact=b)
if decision.status == "reserved":
    notice = b.accept(decision.packet)
    if notice is not None:
        a.acknowledge(notice)
```

Only paths starting at B participate. The sender checks route policy and available funds before consulting B and again when reserving the frame. The stores never hold both write locks at once. An offline peer returns `peer_offline`. An intermediate store must enable relaying.

The simulator snapshots partial sets for D by origin and message ID. Each set uses a bitmap of up to 256 indices. A count or priority mismatch blocks that message with `fragment_conflict`. For matching sets the scheduler skips received indices and selects the earliest due missing fragment, breaking ties by index. If all gaps are waiting for retry, another queued message may use the contact. The path must still fit the entire message. Only a reservation consumes an attempt and route budget.

The snapshot can go stale. It never proves custody or delivery. Complete sets follow normal retries so a lost notice can be recovered. This simulation assumes consistent fragment contents for each ID and defines no wire exchange. Omit `contact` for ordinary selection across all next hops.

### Cumulative route budget

Call `store.set_route_budget(10)` to cap the node's total at ten synthetic units. With `Policy(max_cost=4)`, two four-unit reservations leave two units for all destinations combined. A third attempt can use a cheaper eligible route. If only the four-unit path remains, `dispatch` returns `route_budget_exceeded` without changing the retry schedule. A free path remains usable at zero. The default policy still permits only free attempts.

`store.route_budget()` returns `spent`, `ceiling` and `remaining`. Setting the ceiling replaces the absolute limit without clearing prior spending. Lowering it below spending leaves zero available. Values range from zero through 2^63 − 1. New stores and upgrades from versions before 6 start at zero spent with the maximum ceiling to preserve existing route policies. Earlier databases lack cost history.

Every successful `dispatch` reservation charges the advertised cost once per fragment, including retries. The charge, retry deadline and scheduling rotation commit together under the same database write lock. A lost transfer still consumes its reservation. Restart, clock epoch changes and message deletion preserve the total. The lower-level `outgoing` and `next_outgoing` helpers have no route or price and charge only the bandwidth allowance. Use `dispatch` for cost simulations. No actual calls or payments occur.

## Operating limits and verification

Bound peer tables, advertisements, incomplete messages, retry traffic, disk use and per-origin rates. Apply fair scheduling across priority classes. Show relay costs, link health and pending bytes. Provide a global offline switch and deletion controls. Explain that relays can observe timing and some routing metadata. Do not present this service as guaranteed emergency communication.

Test two independent implementations against shared binary fixtures. Run direct, three-hop, cyclic, partitioned and delayed paths with DNS and WAN disabled. Inject duplication, loss, reordering, reboot during custody, full disks, clock changes, revoked contacts and exhausted quotas. Require zero duplicate inbox entries, zero false delivery indicators, bounded storage and successful receipt after reconnection before expiry. Repeat over physical modem pairs on an isolated line simulator and a provider-authorized cable network. Publish topology, link conditions, goodput, delay, cost and failure logs.
