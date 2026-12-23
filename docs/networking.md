# Networking

The user's side is in the wiki: [Networking](../wiki/en/Networking.md). This page has the contract of the transport and a proposal for what could stand on it.

## The transport (`axiom-net`)

- Sockets of the standard library, no other dependency. A project allows it with `network.enabled` in `ProjectSettings.json`; without that no socket is opened. `Access::Alone` (checks) lets the calls succeed and opens none either.
- One UDP socket for an endpoint, read by a thread of its own, so that the connection lives while a scene loads. A game takes the events at the start of a tick and flushes what it sent at the end.
- `endpoint::Core` and `connection::Connection` have no socket and no clock: tests give them the time and lose, double and mix the datagrams.

| Datagram | Content |
| --- | --- |
| hello, answer (64 bytes) | magic with the version, a hash of the game's name, the client's salt, the token |
| challenge | the salt, a token: a keyed hash of the address, the salt and the time |
| welcome, refused | the salt, the key of the connection or a reason |
| data | the key (64 bits), then frames: a reliable part, a fast message, an acknowledgement, ping, pong |
| bye | the key, a reason |

What comes in is untrusted:

- the server keeps nothing about an address before the token came back from it, and its answers are shorter than what they answer;
- data counts only with the key and from the address of the connection; numbers are read with bounds checks, nonsense inside a connection ends it;
- bytes and messages a second, the length of a message, the parts ahead of their turn (256), the queue of events (16,384 events, 16 MiB) and the clients have limits. What is over a rate is dropped before it is acknowledged, so a reliable sender slows down;
- there is no encryption: who can read the traffic can read and forge it.

Reliable messages are cut into parts of 1100 bytes with running numbers. An acknowledgement names the next part wanted and the 64 after it. Parts are repeated after the round trip and its spread; the window (8…256 parts) grows with what arrives and halves on loss.

## Proposal: synchronizing objects

Not implemented. It should stay a layer above the transport, for any kind of game.

1. **Who decides.** The server runs the game. A **Network Object** component marks what is shared; its owner (the server, or one client) may be asked with `id.net_owner`. Clients send their input or requests, never the outcome.
2. **Identity.** The server gives numbers to shared objects. Those of the scene take theirs from their place in the file; those made later are announced: the prefab's path, the number, the owner, the first state. A prefab has to be one the project has; a client cannot make the server create anything.
3. **State.** The component lists what is sent: place, turn, speed, and fields of scripts by name, each with a type (`float`, `int`, `bool`, `vec3`, `text` with a length), a precision and a rate. Both sides compute a hash of these lists; games that differ do not connect.
4. **Snapshots.** Twenty times a second the server sends each client, as fast messages, the objects that changed since the last snapshot that client acknowledged, the nearest and longest unsent first, within a budget of bytes. Creation, removal and calls go as reliable messages.
5. **Showing it.** A client shows others 100 ms in the past, between two snapshots. Its own character it may move at once and correct when the server says otherwise; scripts opt in, because they have to be able to repeat a tick (`fn net_step(ctx, input)`).
6. **Calls.** `id.net_call("function", value)` runs a function on the server or on all. A script lists those that may be called from outside; everything else is refused.
7. **Limits.** Objects, fields and calls a second for each client, with the same rule as below: over the limit means later or not at all, never a crash.

Open questions for the author of the engine: whether a client may own physics bodies (simpler racing and building games, easier cheating), whether late joiners need the whole history of made meshes, and whether one computer should host without playing (a server without a window needs a build of its own).

A useful order of work: 1–4 without prediction, tested over the lossy line of `axiom-net`; then showing in the past; then calls; prediction last.
