# Podrace room server on Cloudflare

The room server as a Cloudflare Worker, so a community can share one room server without anyone
keeping a machine running. It speaks the same protocol as `podrace-server`
(`Launcher/proto/src/lib.rs`) and is checked against it by `test/protocol.mjs`. Like
`podrace-server`, it only pairs players and passes lobby and signalling messages between them. Game
traffic goes directly between the two players and never touches it.

Guessing room codes is slowed down (`src/guesses.ts`): after 10 different wrong codes in a minute, an address can't
join by code for a minute. The address is the one Cloudflare reports (`CF-Connecting-IP`), an IPv6 /64 counts as one,
and the counts are kept only in memory: they cost no storage writes. An address is kept with its open connection, and
is never stored or logged.

It fits the [Workers free plan](https://developers.cloudflare.com/workers/platform/pricing/). One
SQLite-backed Durable Object holds every room. Its sockets hibernate between messages, so an open
lobby costs almost nothing. A run uses a few dozen requests: hello, ready, start, the link's
signalling, and the end.

One client can't use that up for everyone through the rooms (`src/limits.ts`). A connection that sends more than 300
messages in a minute is dropped. All connections of an address together get 1,500 messages at once and 4 more a second,
and can cause 200 storage writes at once and one more every 5 seconds. It's no
protection from somebody who floods the Worker with plain web requests, which count before any of its code runs. If the
plan's limits are ever used up, the rooms come back at midnight UTC, and it never costs money.

## Shared shader lists

The Worker also keeps runners' shared shader lists (`src/shaders.ts`, `/shaders/GL5E4F.uidcache` and
`/shaders/GL5E4F.efbcopy.uidcache`). Launchers whose players agreed to share send the shader UIDs
their games compiled after each run; every launcher fetches the list before a game starts and adds
it to the game's cache, so shaders compile before the first frame instead of mid-run.

A shader is only served once runners on at least two networks sent it (told apart by a hash of their
address with a random salt the Worker keeps to itself; addresses aren't stored). Uploads are limited
per network per day and the lists are capped. Pipeline records the game couldn't have written are
neither kept nor served, since a bad one crashes the emulator at boot. Only the one format of each list that the
launchers read is taken: change it in `src/shaders.ts` too when it changes in `Launcher/podrace/src/shaders.rs`. To start the lists over, for
instance if a bad entry got in, change `SHADERS_EPOCH` in `wrangler.jsonc` and deploy again. To stop taking new
shaders, if they use too much of the plan, set `SHADER_UPLOADS` there to `"off"` and deploy: the lists are still served.

## Watching live

`/live?code=CODE` (`src/live.ts`) passes a run on to the people watching it. Each run has a Durable Object of its own,
so rooms don't depend on it. A run is one message a second of a few hundred bytes. It isn't stored: the player's
launcher keeps it, and sends a part again to a watcher who missed it. Outgoing messages are free, so watchers cost
next to nothing. All runs together get 150 hours a day, counted 5 minutes at a time, well inside the free plan, because using that up would
stop the rooms too.

## Deploy

Needs Node.js 22.18 or newer and a Cloudflare account (free).

```sh
cd Launcher/cloudflare
npm ci
npx wrangler login      # opens the browser to authorise wrangler with your account
npm run deploy          # prints https://podrace.<your-subdomain>.workers.dev
```

`/version` on the Worker answers with the git hash of the `src` it was deployed from. A Podrace release
stops if its own room server runs anything else (`Tools/podrace/check-room-server.sh`).

Players enter `podrace.<your-subdomain>.workers.dev` under *Room server*. The launcher connects to a
domain over `wss://`. To use your own domain, add a
[custom domain](https://developers.cloudflare.com/workers/configuration/routing/custom-domains/)
to the Worker.

Live logs (joins and leaves, by random id and room code; no names): `npx wrangler tail`.

## Develop

```sh
npm run dev                                   # ws://127.0.0.1:8787
npm test                                      # the protocol test against it
node test/shaders.mjs http://127.0.0.1:8787   # the shared shader lists
node test/protocol.mjs ws://127.0.0.1:47800   # the same test against podrace-server
node test/guesses.mjs                         # the limit on wrong room codes, by itself
node test/limits.mjs                          # and those on what one client sends
node test/live.mjs ws://127.0.0.1:47800       # and live watching
npm run check                                 # TypeScript
```

`npm test` passes `--dev` to the protocol test: `wrangler dev` takes a client's address from the `CF-Connecting-IP`
it sends, so the test can try the limit on wrong room codes from many addresses. Leave it out against any other server.

A socket that never sends its hello gets the error after 10 seconds. On Cloudflare the close that
follows reaches the client about 10 seconds later; under `wrangler dev` it never does, so the last
test fails locally, and only locally.
