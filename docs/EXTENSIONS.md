# Making extensions for Rusty Panel

An extension adds something to the panel itself: greet players, post in a chat app when a server crashes, restart a server when it's slow, show a page with statistics. Anyone can make one. You write it in JavaScript, pack it in a .zip, and people add it on their panel's **Extensions** page.

Extensions are not Minecraft plugins. Plugins, mods and add-ons for a server go in that server's **Add-ons** tab.

## Your first extension in 4 steps

1. In your panel, open **Extensions** and press **Download the example**. You get `player-greeter.zip`, which works as it is.
2. Unpack it and change `extension.json` (give it your own `id`, `name` and `author`) and `main.js`.
3. Select the files, not the folder around them, and make a .zip. (A .zip with one folder in it works too, like the one GitHub makes with **Code > Download ZIP**.)
4. On the **Extensions** page, press **Add extension** and pick your .zip. Look at the **Log** to see what it does.

To try a change, upload the new .zip. An extension with the same `id` is updated, and keeps its settings and storage.

## What's in the .zip

| File | |
|---|---|
| `extension.json` | Needed. Its name, what it wants to be allowed to do, and its settings. |
| `main.js` | Needed. The program. It starts when the extension is turned on. |
| `page.html` | If it's there, the extension gets its own page in the panel's menu. |
| `icon.png` | If it's there, a square picture of 256 KB at most. |
| other `.js` files | Use them with `import { x } from "./lib/x.js"`. |

Limits: 10 MB packed, 20 MB unpacked, 200 files, 4 MB of JavaScript.

## extension.json

```json
{
  "api": 1,
  "id": "crash-alert",
  "name": "Crash Alert",
  "version": "1.0.0",
  "author": "Your name",
  "description": "Tells my website when a server crashes.",
  "website": "https://github.com/you/crash-alert",
  "permissions": ["servers.read", "network"],
  "hosts": ["api.example.com"],
  "settings": [
    { "key": "token", "label": "API token", "type": "secret", "help": "From your account page." },
    { "key": "message", "label": "Message", "type": "text", "default": "{server} crashed" }
  ]
}
```

- `api` is 1. `id` is small letters, digits and dashes. Never change the `id` after people use your extension.
- `description`, `author`, `website` (https only), `permissions`, `hosts` and `settings` can be left out.
- A setting's `type` is `text`, `long` (several lines), `number`, `switch`, `choice` (with `"options": ["a", "b"]`) or `secret`. A secret is never shown again in the panel, and can't have a default. When the owner saves a setting, your extension starts again with the new values.

## Permissions

An extension can do nothing with the servers or the internet until the panel's owner allows it. They see your list when they install it, can leave some out, and pick which servers it gets. Ask only for what you use: a short list gets installed more.

| Permission | What it lets you do |
|---|---|
| `servers.read` | `servers.list`, `servers.get`, and the events `start`, `stop`, `crash`, `backup`, `install`, `join` and `leave` |
| `console.read` | `servers.console`, and the events `console` and `chat` |
| `console.write` | `servers.command` |
| `power` | `servers.start`, `servers.stop`, `servers.restart` |
| `backups` | `servers.backup` |
| `files.read` | `servers.files`, `servers.readFile` |
| `network` | `panel.fetch`, only to the websites in `hosts` |

If the owner left one out, the call throws a `PanelError` that says so. `panel.info.permissions` lists what you got.

## What `main.js` can use

It's modern JavaScript (modules, `async`, classes). There's no Node.js and no browser in it: no `require`, `document` or `process`. Everything goes through `panel`. The calls answer at once, so you don't need `await`.

### Events

```js
panel.on("join", (e) => {
  panel.log(`${e.player} joined ${e.server.name}`);
});
```

Every event has `e.server.id`, `e.server.name` and `e.time` (in seconds, like Unix time).

| Event | When | Also has |
|---|---|---|
| `start`, `stop`, `crash` | a server is up, was stopped, or crashed | `text` |
| `backup`, `install` | a backup was made, or the server software was installed | `text` |
| `join`, `leave` | a player joined or left | `player`, `text` |
| `chat` | a player wrote in the chat (Minecraft's own Bedrock server doesn't show chat, so not there) | `player`, `text` |
| `console` | a new line in a server's Terminal | `line` |

### Servers

```js
panel.servers.list()                 // every server you were given
panel.servers.get(id)                // one of them
panel.servers.command(id, "say Hi")  // one line, like in the Terminal
panel.servers.console(id, 50)        // its last 50 lines (1000 at most)
panel.servers.start(id)              // also stop(id) and restart(id)
panel.servers.backup(id)
panel.servers.files(id, "world")     // [{ name, folder, size, modified }]
panel.servers.readFile(id, "world/stats/abc.json")  // text files up to 1 MB
```

A server looks like this:

```js
{ id, name, edition: "java", type: "paper", version: "26.4.1", port: 25565, status: "running",
  players: ["Ayub"], maxPlayers: 20, startedAt: 1767110400, cpu: 12.5, memory: 2147483648, memoryLimitMb: 4096 }
```

`edition` is `java`, `bedrock` or `bot`. `status` is `stopped`, `installing`, `starting`, `running` or `stopping`. `start`, `stop`, `restart` and `backup` only begin the work. The `start`, `stop` and `backup` events tell you when it's done.

With bots you can only see their status and start or stop them. Their terminal and files stay private.

### Timers

```js
panel.every(60, () => { /* every 60 seconds */ });
const t = panel.after(10, () => { /* once, in 10 seconds */ });
panel.cancel(t);
```

`setTimeout` and `setInterval` work too, in milliseconds.

### Storage

What you save stays when the panel restarts or is updated. Removing the extension deletes it. 1 MB in all.

```js
panel.storage.set("visits", { Ayub: 3 });   // anything JSON can hold
panel.storage.get("visits", {});            // {} when there's nothing yet
panel.storage.remove("visits");
panel.storage.keys();
```

### Web requests

```js
const r = panel.fetch("https://api.example.com/alerts", {
  method: "POST",
  headers: { Authorization: "Bearer " + panel.settings.token },
  body: { text: "Survival crashed" },   // an object is sent as JSON
});
if (!r.ok) panel.log("It said", r.status, r.text);
const data = r.json();
```

Only `https://` and only the websites in `hosts`, by their exact name. A redirect isn't followed: you get it as the answer. Answers can be 1 MB. Addresses on the owner's home network are refused. An owner who wants to allow one adds `RUSTY_EXTENSION_LOCAL_HOSTS=name.example.com` to the panel's Docker settings.

### The rest

- `panel.settings.message`: your settings, by their `key`.
- `panel.log(...)` and `console.log(...)` write in the extension's log. So do errors.
- `panel.info`: `{ id, name, version, panel, permissions }`.

## Your own page

`page.html` is one file with its own `<style>` and `<script>`. It already has the panel's look, light or dark: use `<div class="card">`, `<button class="primary">`, `<table>`, and colours like `var(--accent)`, `var(--muted)` and `var(--line)`.

The page asks `main.js` for what it needs:

```js
// main.js
panel.page.on("visits", (data, user) => panel.storage.get("visits", {}));
```

```html
<!-- page.html -->
<div id="out"></div>
<script>
  panel.call("visits", { any: "data" }).then((v) => {
    document.querySelector("#out").textContent = JSON.stringify(v);
  });
</script>
```

- `panel.call(name, data)` gives a promise. If your function throws, the promise fails with that message.
- `user` is `{ name, admin }`: who has the page open. Only admins can open it, unless the owner lets everyone.
- While you answer a normal user's page, `panel.servers` only does what that user may do themselves.
- `panel.toast("Saved")` shows a short message. `panel.toast("Oops", true)` shows it in red.
- `await panel.user` gives the same `{ name, admin }` in the page.

The page is locked in a frame: it can't load anything from the internet, open other pages, or use the panel's sign-in. Put pictures in as `data:` addresses. Show names and chat with `textContent`, never `innerHTML`, because players choose them.

## Limits

These keep one extension from slowing down the panel or the servers:

- Each event, timer or page request may run for 5 seconds, not counting time waiting for `panel`. One that takes longer is stopped. After 5 in 10 minutes, the extension is turned off.
- 64 MB of memory, 100 timers.
- 60 commands in 10 seconds, 60 web requests a minute, 20 starts and stops in 10 minutes, 10 backups an hour, 300 storage changes a minute, 300 file reads a minute, 300 log lines a minute.
- A crash doesn't touch the panel or the servers. The extension starts again after 5 seconds, and is turned off after 3 crashes in 10 minutes.

## What an extension never gets

Users, passwords, API keys, the Discord bot's token, bots' secrets and files, the panel's settings, other extensions, and the computer the panel runs on. It also can't change a server's files, because on a Minecraft server a changed file can become a program that runs with the panel's rights.

## Sharing it

Send people the .zip, or put the files in a GitHub repo: the .zip from **Code > Download ZIP** can be added as it is. Write in your README which permissions you ask for and why.

Your extension can use any license you like. The example extension, player-greeter, is under the MIT license, so you can copy from it freely as long as you keep its copyright line.
