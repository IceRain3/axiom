**English** · [[Русский|Сеть]]

Scripts can connect computers: one player opens a server, others join it, and all of them exchange messages. The engine only delivers bytes. What is in them and how players move by them is up to your game.

Allow the network first: **File › Build settings › Allow the network**. Without it `ctx.net_host` and `ctx.net_connect` give an error.

## Server and client

```rust
// The "Host a game" button
fn on_host(ctx, button) {
    ctx.net_host(7777, #{ max_clients: 8 });
}

// The "Join" button
fn on_join(ctx, button) {
    // Leave first, if we have been somewhere
    ctx.net_disconnect();
    ctx.net_connect("192.168.0.5:7777");
}

fn on_net_connect(ctx, peer) {
    if ctx.net.role == "client" { ctx.net_send(0, "Hello!"); }
}

fn on_net_disconnect(ctx, event) {
    print(`${event.peer} is gone: ${event.reason}`);
}

fn on_net_message(ctx, event) {
    let words = event.data.to_text();
    if words == () { return; }
    // The server passes the words of one on to all
    if ctx.net.role == "server" { ctx.net_send_all(words); }
    print(words);
}
```

To a client the server is peer `0`. To the server its clients are `1`, `2`, `3`…, and no number comes twice. Clients do not see each other: the server passes everything on.

The connection outlives `ctx.load_scene`: players may join in the menu and play in another scene. A restart of the game closes it.

## Reliable or fast

- `net_send` and `net_send_all` deliver everything, whole and in order. For events: a shot, a door, words in a chat.
- `net_send_fast` and `net_send_all_fast` neither wait nor repeat: a message of up to 1100 bytes comes once or is lost. For what is sent all the time: the places of players.

## Numbers instead of text

Lists of numbers turn into bytes and back. Every number of `ints` and `floats` takes 4 bytes.

```rust
fn update(ctx) {
    // Twenty times a second
    if ctx.net.connected && ctx.frame % 3 == 0 {
        ctx.net_send_all_fast(floats([ctx.x, ctx.y, ctx.z]).to_bytes());
    }
}

fn on_net_message(ctx, event) {
    // Do not trust the data of others: check the length and the numbers
    if !event.fast || event.data.len != 12 { return; }
    let at = event.data.to_floats();
    let ghost = ctx.find("Ghost");
    if ghost != -1 && abs(at[0]) < 1000.0 {
        ghost.position = vec3(at[0], at[1], at[2]);
    }
}
```

## All of the network

| Function | What it does |
| --- | --- |
| `ctx.net_host(port)`, `ctx.net_host(port, limits)` | open a server; port `0` is any free one |
| `ctx.net_connect("address:port")`, `ctx.net_connect("address:port", limits)` | join; the answer comes to `on_net_connect` or `on_net_disconnect` |
| `ctx.net_disconnect()`, `ctx.net_disconnect(peer)` | leave or close the server; send one away |
| `ctx.net_send(peer, data)`, `ctx.net_send_all(data)` | reliable, to one or to all |
| `ctx.net_send_fast(peer, data)`, `ctx.net_send_all_fast(data)` | fast, without a promise |
| `ctx.net_ping(peer)` | milliseconds there and back or `()` |
| `ctx.net` | `#{role, connected, peers, port}`; `role` is `"server"`, `"client"` or `""` |
| `bytes(text)`, `list.to_bytes()` | make bytes |
| `data.to_text()`, `data.to_ints()`, `data.to_floats()` | read them; `to_text` gives `()` when it is no text |

Data is a list of `bytes` or a text. Sending returns `false` when the peer is not there or its queue is full (8 MiB).

| Called in all scripts | When |
| --- | --- |
| `on_net_connect(ctx, peer)` | a connection is open |
| `on_net_disconnect(ctx, event)` | it is closed: `event.peer`, `event.reason` |
| `on_net_message(ctx, event)` | a message: `event.peer`, `event.data`, `event.fast` |

Reasons: `left` went by itself, `kicked` sent away by the server, `silence` 10 seconds of nothing, `no_answer` nobody answered in 5 seconds, `full` no room, `other_game` another game (the name in the build settings differs), `bad_message` sent what it may not.

## Limits

| Limit | At first | Possible |
| --- | --- | --- |
| `max_clients` clients of a server | 16 | 1…256 |
| `max_message` bytes of a reliable message | 65,536 | up to 4,194,304 |
| `max_rate` bytes a second from one peer | 1,048,576 | 4096…104,857,600 |
| `max_messages` messages a second from one | 2000 | 10…100,000 |

What is over the rate is not taken: fast messages are lost, reliable ones come later. A message that is too long ends the connection.

## Safety and the internet

- Nothing is encrypted. Do not send passwords.
- Whatever comes in may have been written by anybody. Let the server decide what is allowed: the client asks, the server checks.
- The network uses UDP. To let others join over the internet, open the port on the router of the server by hand. A server listens on IPv4.
- `axiom project check` does not go on the network: the calls succeed and nobody answers.
- The game does not synchronize objects by itself: your script sends places, health and new objects.
