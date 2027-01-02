# Hosting your own room server

The room server pairs two launchers by room code and passes the lobby and the link's setup
messages between them. It never carries game traffic: once a run starts, the two games talk to
each other directly, and the room server only matters again if a player's launcher has to get
back into the room.

Most groups don't need one. Podrace uses its own server,
`podrace.podrace-room-server.workers.dev`, unless you enter another under *Settings → Online →
Room server*. Host your own if you'd rather not depend on Podrace's, or to play on a network
that can't reach the internet.

There are three ways, from least to most setup:

| | Runs on | Players reach it by | Encrypted |
|---|---|---|---|
| [Host from the launcher](#host-from-the-launcher) | The host's computer, while the launcher is open | LAN, VPN or a forwarded port | No |
| [`podrace-server`](#run-podrace-server) | Any always-on machine | Its address, ideally behind a TLS proxy | With a proxy |
| [Cloudflare Worker](#deploy-the-cloudflare-worker) | Cloudflare's free plan | `podrace.<you>.workers.dev` | Yes |

Every player in a room must use the same room server. A room code from one server doesn't exist
on another.

## Host from the launcher

The host opens *More…* in the **Co-op** card on **Play** and turns on **Host on this computer**. The launcher runs
the room server itself on TCP port 47800 (change it under *Settings → Online → Hosting port*).
The partner enters the host's address under *Settings → Online → Room server* and joins with
the code.

The partner has to reach that port on the host's computer:

- **On the same network:** the host's local IP address, such as `192.168.1.20`, or its computer
  name.
- **Through [Tailscale](https://tailscale.com)** or another VPN: the host's VPN address or
  Tailscale machine name. This also helps when the direct link won't connect.
- **Over the internet:** forward TCP port 47800 on the host's router and give the partner its
  public IP address. Allow the port through the host's firewall too.

The room closes when the host closes the launcher. This connection isn't encrypted, and the
two games make the keys for their link over it, so prefer a VPN to an open port.

## Run podrace-server

`podrace-server` is in every release zip, next to the launcher (`podrace-server.exe` on Windows).
It's the same server the launcher hosts, as a program on its own for a machine that stays on.

```sh
./podrace-server                    # listens on 0.0.0.0:47800
./podrace-server 127.0.0.1:47800    # only this machine, for use behind a proxy
```

It keeps rooms in memory and writes nothing to disk. Joins and leaves are printed to standard
error. To build it from source: `cargo build --release --manifest-path Launcher/Cargo.toml -p podrace-server`.

Guessing room codes is slowed down: after 10 different wrong codes in a minute, an address can't join by code for a
minute, and gets **Too many wrong room codes. Wait a minute and try again.** Connections from the server's own
machine are never limited.

A connection that sends a room more than 300 messages in a minute is dropped, and so is one that doesn't take what it's
sent. Players don't get near either.

### Put it behind TLS

The two games encrypt their link, with keys that they make through the room server. Anyone who can
listen in on that gets the keys, and could read or fake what the games send. So a server that other
players reach over the internet should be behind a TLS proxy.

With [Caddy](https://caddyserver.com), which gets the certificate itself and passes WebSockets
through, the whole `Caddyfile` is:

```caddyfile
rooms.example.org {
    reverse_proxy 127.0.0.1:47800
}
```

Run `podrace-server 127.0.0.1:47800` beside it, and players enter `wss://rooms.example.org`. With the
name alone, a launcher that can't connect over TLS would [try without](#what-players-enter).
nginx and other proxies work too, as long as they pass the WebSocket upgrade.

Behind a proxy on the same machine, `podrace-server` sees the proxy's address for every player, so it can't tell who
is guessing room codes and limits nobody. Each try is a new connection, so a limit on new connections per address
in the proxy can slow guessing instead. The Worker doesn't have this gap.

### Keep it running

On Linux, a systemd unit restarts it after crashes and on boot. In
`/etc/systemd/system/podrace-server.service`:

```ini
[Unit]
Description=Podrace room server
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=/opt/podrace/podrace-server 127.0.0.1:47800
DynamicUser=yes
Restart=on-failure

[Install]
WantedBy=multi-user.target
```

Then `sudo systemctl enable --now podrace-server`, and `journalctl -u podrace-server -f` to
watch joins and leaves.

## Deploy the Cloudflare Worker

The Worker is the room server as a [Cloudflare Worker](https://developers.cloudflare.com/workers/),
the same way Podrace's own server runs. It fits Cloudflare's free plan, needs no machine of your
own, and is always on `wss://`. It slows down guessing room codes in the same way as `podrace-server`, by the
address Cloudflare reports for each player. [Launcher/cloudflare](../Launcher/cloudflare/README.md) has the
steps: install Node.js 22.18 or newer, then `npm ci`, `npx wrangler login` and `npm run deploy`
in `Launcher/cloudflare`. It prints an address, and players enter `wss://podrace.<your-subdomain>.workers.dev`.

Shared shader lists always come from Podrace's own server, whichever room server you use.

## What players enter

The launcher reads the *Room server* field like this:

- **A domain name**, such as `rooms.example.org`: `wss://rooms.example.org` first, then
  `ws://rooms.example.org:47800`.
- **An IP address, a one-word computer name, or `host:port`**: `ws://` on port 47800, or the
  port given.
- **A full `wss://` or `ws://` address**: used as it is.

Leaving the field blank uses Podrace's own server.

## Mid-run drops

When a launcher loses the room server during a run, the server holds that player's seat for two
minutes. The launcher retries and takes the seat back with a token the server gave it when it
joined. Setup messages sent to the away player while the seat is held are kept and delivered when
they're back. After two minutes the seat is given up and that player gets
"The room server no longer holds your seat."

While a seat is held, the room counts as full, so no one else can take it.

`podrace-server` holds seats in memory, so restarting it drops every room. The Worker keeps held
seats in its storage across restarts.

## Updating

Update your room server when you update Podrace, before your players do. Podrace 1.0 doesn't use a server
older than 0.9.22: the launcher leaves the room and says **This room server is too old for this Podrace.
Whoever runs it has to update it.** Watching a run live needs one from 0.9.23 or later, so update to 1.0 to have everything.

If the protocol itself changes, launchers say **This room server speaks protocol N, your launcher
M: update Podrace.** until the server matches. For `podrace-server`, replace the program with
the one from the new release's zip and restart it. For the Worker, pull the new release and
run `npm run deploy` again.

## Check it works

From a checkout, `Launcher/cloudflare/test/protocol.mjs` runs the protocol test against any room
server:

```sh
cd Launcher/cloudflare && npm ci
node test/protocol.mjs wss://rooms.example.org
```

Or open a room from one launcher and join it from another. If both players appear in the lobby,
the room server works. A link that stays on **Finding a path to
your partner…** is the direct link between the games, not the room server: see
[Troubleshooting](TROUBLESHOOTING.md).
