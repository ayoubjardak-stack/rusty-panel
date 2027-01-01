# Changelog

## 1.3.0 (2027-01-01)

- **A new look for the whole panel.** Every page, window and menu is redrawn, in the dark and the light theme. Everything the panel could do before is still there.
  - **Dashboard:** each server shows its type, status, players, CPU and memory in one clear row. With more than six servers there's a box to find one. Import is a button here too.
  - **A server's page:** uptime, CPU, memory, players and the address (with a Copy button) are in one strip, so the Terminal starts near the top. **How to join** opens in a window. Clone, Start all and Stop all are in the **...** menu.
  - **Config:** settings are in groups with the help under each box, and the Save bar stays in view and says when something isn't saved. server.properties has a box to find a setting, and true/false settings are lists.
  - **Files:** drop files anywhere on the list to upload them. The editor is bigger, says when a file isn't saved yet, and asks before it closes with changes.
  - **Metrics:** point at a chart to see the value at that moment.
  - **Panel settings** has a list of its parts beside it on wide screens.
- **Made for phones.** The menu slides in from the side, tables turn into cards, windows open from the bottom and nothing runs off the screen.
- Any accent colour stays readable: the words on buttons and the links adjust to it.
- Works better with a keyboard and a screen reader: Escape closes windows and menus, and buttons with only an icon have names.
- The Copy buttons also work when the panel is opened over plain http.
- Fixed: the first-time disclaimer had no background of its own. The on/off switches for webhooks were drawn wrong. A page that was still loading could cover the page you had gone to.

## 1.2.1 (2026-12-30)

- **The license is now the GNU GPL version 3 only** (GPL-3.0-only) instead of MIT. [LICENSE](LICENSE) has the full text. Panel settings > About links to the source code on GitHub, and the first-time disclaimer says GPLv3, so everyone sees it once more.
- Versions up to 1.2.0 were released under the MIT license. Copies of those versions that people already have stay under MIT. Everything from 1.2.1 on is GPLv3.
- The bot starter code and the example extension stay under the MIT license, so bots and extensions built from them can use any license. Each folder has its own LICENSE file.
- A **Docs** link at the bottom of the sidebar opens the guides on the Rusty Panel website. It stays in view when the server list is long.
- Fixed: after `list uuids` was typed in a Java server's console, a player who then left still showed as online.

## 1.2.0 (2026-12-30)

- **Extensions.** Rusty Panel itself can now be extended, by anyone. An extension is a .zip with some JavaScript: it can greet players, react when a server crashes, run things on a timer, talk to a website, and add its own page to the panel's menu. Admins add them on the new **Extensions** page, turn them on or off, change their settings, see their log and remove them.
  - Before one is added, the panel shows what it wants to do (see servers, read the console, send commands, start and stop, make backups, read files, use named websites). You choose what to allow and on which servers, and can change that later. An update that wants more shows it first.
  - Each extension runs in a process of its own with no files, no network and no programs. If it crashes, hangs or uses too much memory, the panel and the servers go on, and after three crashes it's turned off.
  - Extensions never get users, passwords, API keys, tokens, bots' secrets or the panel's settings, and they can't change files. What they do is in the audit log.
  - **Make your own:** download the example from the Extensions page, or read [docs/EXTENSIONS.md](docs/EXTENSIONS.md).
  - Extensions are kept in the data folder, so they stay when you update the panel. `RUSTY_EXTENSIONS=off` starts the panel without them.

## 1.1.0 (2026-12-30)

- **Bots.** Rusty Panel now runs bots next to your Minecraft servers: Python, Node.js (JavaScript or TypeScript), Rust, Go, Java (.jar) and any other Linux program or script. Upload a .zip or the files, or start from a small Discord bot that works. Libraries are installed and Rust and Go projects are built for you.
  - Each bot has its own Terminal, Variables, Files, Setup, Schedule, Backups, Config and Metrics, and restarts when it crashes.
  - Tokens go in the Variables tab. A secret is never shown again, is hidden in the Terminal, and is left out of the bot's files and backups.
  - A bot can only reach its own folder and the internet, not your servers' files, the panel's settings or other bots.
  - Only admins create bots. Normal users get the bots you give them, with the same permissions as servers.
- **Velocity network template.** One window makes a Velocity proxy and two Paper servers, connects them and installs the plugins you tick: LuckPerms, Maintenance, ViaVersion, ViaBackwards, EssentialsX, WorldEdit, WorldGuard, CoreProtect and Chunky.
- **Servers behind a Velocity proxy** can be picked in the proxy's Config tab (Paper, Purpur, Leaf and Folia), like with WaterdogPE. Rusty Panel sets up Velocity's modern forwarding on both sides. **Start all** and **Stop all** buttons on the proxy.
- **PocketMine-MP servers**, a new Bedrock server type for plugins. The original project stopped in July 2026 and doesn't work with today's Minecraft, so Rusty Panel installs the Axolotl-PM team's version, which follows new Minecraft versions. The Add-on store shows Poggit plugins made for its API (5).
- BetterAltay's Players tab can ban players, and its whitelist buttons and backups use the right commands now.
- **Discord link.** A new Discord tab links a server to a channel in your own Discord, with your own Discord bot: game chat in Discord, Discord messages in the game, who joins and leaves, and when the server starts, stops or crashes. `!status` in the channel shows who's playing. The panel talks to Discord itself, with no service in between.
- Fixed: in the file manager, a link inside a server's folder that pointed at a file that didn't exist yet could be used to write outside the folder.
- `panel.json` can now be read only by the panel's own user.
- The Docker image has Python, Node.js's and Rust's build tools and git in it, so it is bigger: about 305 MB to download.

## 1.0.1 (2026-12-26)

- Velocity now starts. Current Velocity builds need Java 25, but Rusty Panel gave them Java 21, so they stopped with "class file version 69.0". Velocity now uses the image's Java 25, like WaterdogPE.

## 1.0.0 (2026-12-26)

- **Operators box** on every server's Players tab, for Java, Bedrock and BetterAltay. Names with spaces work. On Bedrock you can add players who are offline: Rusty Panel keeps the list and makes them op again each time they join, so op stays even behind a WaterdogPE proxy, where Bedrock gets no Xbox ID and can't save it.
- **WaterdogPE `/server` fixed.** The command checks `waterdog.player.transfer`; Rusty Panel gave a different permission, so `/server` said no. Everyone can use it by default, and you can name players who always can.
- **config.yml in the proxy's Config tab**, shown without its comment lines, checked before saving, with the old file kept as `config.yml.bak`.
- Servers behind a proxy no longer warn about their port.
- The proxy's Players tab shows who's online and links to the servers behind it.
- The proxy console explains commands WaterdogPE doesn't have, like op, kick and list, and names with spaces.

## 0.7.x (2026-12-25)

- 0.7.4: the new icon in browser tabs too.
- 0.7.3: the Bedrock add-on catalog starts empty.
- 0.7.2: new icon; updates and the installer come from rusty-panel.vercel.app; `casaos.yml` lists every port on its own line, above Crafty's ports.
- 0.7.1: WaterdogPE settings and plugins in its Config; a first-time disclaimer; the Minecraft EULA asked only for servers that run Mojang's code; a Poggit plugin store for BetterAltay; a warning when a server's port isn't opened by Docker.
- 0.7.0: WaterdogPE proxy (pick the Bedrock servers behind it, `/server` to switch, CloudburstMC plugin list) and BetterAltay servers.

## 0.6.x (2026-12-23 to 2026-12-25)

- 0.6.9: one-way Beta APIs switch for Bedrock worlds.
- 0.6.8: the container starts when the image is built on Windows (line endings).
- 0.6.7: clearer How to join box when the panel runs on another computer.
- 0.6.6: fixed "container is unhealthy" after the non-root change.
- 0.6.5: coloured tiles for add-ons without a picture.
- 0.6.4: Java + Bedrock servers use the newest Paper that Geyser supports; servers run as a non-root user.
- 0.6.3: the version you run, the newest version and the copyright in the panel.
- 0.6.2: Java + Bedrock (crossplay) servers, an Installed add-ons tab, Vatonage browsing, the one-line installer.
- 0.6.1: Bedrock TCP ports and the How to join box.
- 0.6.0: quick start after updates, webhooks, import, clone, audit log, two-factor sign-in, API keys, per-user permissions.

## 0.5.0 and earlier (2026-12-23)

- 0.5.0: HTTPS with a self-signed certificate.
- 0.4.0: quick timers, CurseForge without a key, faster downloads, wide port ranges like Crafty.
- 0.3.0: schedules, metrics, crash restart, more server types, the right Java for each Minecraft version.
- 0.2.0: CurseForge store, Panel settings, Bedrock download fix.
- 0.1.0: first version: Java and Bedrock servers, console, files, backups, players, users and the add-on store.
