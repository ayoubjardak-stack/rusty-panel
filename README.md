<p align="center"><img src="web/logo.svg" width="112" alt="Rusty Panel icon"></p>

# Rusty Panel

Website: https://rusty-panel.vercel.app · What's new: [CHANGELOG.md](CHANGELOG.md)

A web panel for running Minecraft servers, written in Rust. It runs **Java** and **Bedrock** servers side by side, in the style of Crafty Controller, and your **bots** next to them.

## Features

- **Dashboard** with host CPU and memory, every server's status, players, CPU and memory, and start/stop buttons.
- **Create servers**, downloaded and set up for you:
  - Java plugins: Paper, Purpur, Leaf, Folia
  - Java mods: Fabric, Quilt, Forge, NeoForge
  - Java + Bedrock (crossplay): a Paper server with Geyser, Floodgate, ViaVersion and ViaBackwards added for you, so Bedrock players and older Java versions can join. It gets a Java port and a Bedrock port.
  - Vanilla, the Velocity proxy, and Pumpkin (a server written in Rust that Java and Bedrock players can both join on two ports, still experimental)
  - Your own server jar
  - Bedrock: Mojang's Bedrock Dedicated Server, and PocketMine-MP or BetterAltay (Bedrock servers written in PHP that run PocketMine plugins)
  - WaterdogPE: a proxy that joins Bedrock servers behind one address, with /server to switch
- **Velocity network**: one window makes a Velocity proxy and two Paper servers, connects them and installs the plugins you tick. See [Velocity network](#velocity-network).
- **Bots** in Python, Node.js, Rust, Go, Java or anything else that runs on Linux, with the same console, files, backups, schedules and crash restart as servers. See [Bots](#bots).
- **Discord link**: chat between a server and a channel in your own Discord, with joins, leaves and the server's status. See [Link a server with your Discord](#link-a-server-with-your-discord).
- **Server details** like Crafty: status, start time, uptime, CPU, memory, players, version and type.
- **Schedules**: restart, start, stop, back up or send commands every few minutes, hours or days, or once after a delay, with the next run shown and an on/off switch. Players can get a 30 second warning first.
- **Quick timers**: one click for "Restart every 24 hours", "Stop in 5 minutes", "Back up every day" and more, from the **Timers** button or the Schedule tab.
- **Fast installs**: downloads stream with a big buffer and show their speed in MB/s, the Bedrock server unpacks on several threads with a file count as it goes, and a **Cancel** button stops an install.
- **Metrics**: CPU, memory and player graphs for the last hour, 6 hours or day.
- **Crash detection**: a server that crashes is restarted (at most 3 times in 10 minutes). Exit codes you list count as a normal stop.
- **Public status page** at `/#/status` for the servers you choose.
- **Start, stop, restart and kill**, with a clean save-and-stop when the panel or Docker shuts down.
- **Live console** in the browser, with command history (arrow keys).
- **Players**: who's online, kick, op, ban (Java), whitelist or allowlist, and the ops, ban and whitelist lists. The **Operators** box works for Java, Bedrock, PocketMine and BetterAltay, and names with spaces work. On Bedrock you can add players who are offline: Rusty Panel keeps the list and makes them op again each time they join, so op stays even behind a WaterdogPE proxy, where Bedrock gets no Xbox ID and can't save it.
- **File manager**: browse, edit text files (Ctrl+S saves), upload by drag and drop, download, rename, delete, new files and folders.
- **Backups**: zip the whole server (the server is told to save first), download, restore and delete.
- **Built-in add-on store**:
  - Java: plugins and data packs from [Modrinth](https://modrinth.com) and [CurseForge](https://www.curseforge.com/minecraft), matched to your server's version.
  - Bedrock: add-ons, texture packs and maps from CurseForge (the default source), a catalog of add-ons from GitHub releases (admins can add more), [Vatonage](https://vatonage.com) to browse (you download on their site, then upload here), and upload of `.mcaddon`, `.mcpack` and `.mcworld` files. Packs are unpacked and turned on for the world automatically.
  - An **Installed** tab with each add-on's icon, real name (from its language file, without colour codes) and version, the behavior and resource halves shown as one add-on, and tick boxes to remove several at once.
- **Update Center**: change the Java version, get the newest Bedrock server, or upload server files yourself (a Bedrock server zip from minecraft.net, or any server jar).
- **Config**: name, port, memory, Java arguments, start command, stop command, autostart delay, shutdown timeout, ignored crash exit codes, old log cleanup, auto start, crash detection, total player count, public status page and a `server.properties` editor.
- **Extensions**: add things to the panel itself, made by anyone, and allow each one only what you want. See [Extensions](#extensions).
- **Webhooks**: messages in Discord, or any app that takes JSON webhooks, when a server starts, stops, crashes, makes a backup or gets updated, or a player joins or leaves. Each webhook can be for some servers or all, and has a Test button.
- **Import a server**: bring in a server you already have, like one from Crafty, from a zip of its folder or from a folder you copy into `data` next to `docker-compose.yml`.
- **Clone a server** (in the **...** menu of its page): copy a stopped server with its worlds, config and schedules onto a new port.
- **Audit log**: who signed in, started, stopped, sent commands, changed files, config, users or settings, and when.
- **Two-factor sign-in**: codes from an authenticator app, with one-time recovery codes. Too many wrong tries pause sign-in for that user for 10 minutes.
- **API keys**: let scripts and bots use the panel's API with `Authorization: Bearer <key>`.
- **Permissions**: for each normal user, pick what they can do on their servers: start and stop, console commands, players, files, backups, schedules, config, add-ons and updates.
- **Backup options**: leave folders or file types out of backups, turn compression off for speed, and back up before every update.
- **HTTPS** like Crafty: a self-signed certificate out of the box, or your own one from Panel settings.
- **Panel settings**: panel name, dark or light theme, accent colour, memory for new servers, how many backups to keep, the CurseForge key or proxy, and the Bedrock catalog.
- **Beta APIs** (Bedrock): a switch in Config > World options turns on the Beta APIs experiment in the world's `level.dat`, for script add-ons that need it. Like in Minecraft, it can't be turned off again; a copy of the old file is kept as `level.dat.before-beta`.
- **Version and updates**: the sidebar shows the version you run and an "Update to ..." link when a newer one is out. **Panel settings > About** shows both versions, a **Check now** button and how to update. The newest version is read from `https://rusty-panel.vercel.app/version.json`, or the old `https://ayoubcraft.vercel.app/rusty-panel/version.json` if that fails (set `RUSTY_UPDATE_URL` to use another file, or `RUSTY_UPDATE_CHECK=off` to never check).
- **Users and logins**: admin and user roles, per-server access for users, password changes. Passwords are stored with Argon2.

## Install with one line (Linux and macOS)

On a Linux PC, a CasaOS box, a Raspberry Pi or a Mac that has Docker, open a terminal and run:

```
curl -fsSL https://rusty-panel.vercel.app/install.sh | sh
```

It makes a `rusty-panel` folder in your home folder with a `docker-compose.yml` and a `.env` file, downloads the Rusty Panel image from Docker Hub and starts it on https://localhost:8000. Run the same line again to update. To change the ports, put them in front of `sh`, like `curl -fsSL https://rusty-panel.vercel.app/install.sh | PANEL_PORT=8080 sh`, or edit `.env` afterwards. The script is [install.sh](install.sh) in this repo.

### CasaOS

The install line works on CasaOS too: open its terminal (or SSH into the box) and run it there.

The easiest way is the Rusty Panel app store for CasaOS: in CasaOS open **App Store**, paste `https://rusty-panel.vercel.app/casaos-store.zip` in the box next to **Add**, then install Rusty Panel from it. It uses the same ports as the file below. Its source is in [casaos-store/](casaos-store/).

To add Rusty Panel as a custom app instead, use [casaos.yml](casaos.yml): in CasaOS open **App Store**, then **Custom Install**, then **Import**, and paste the file. CasaOS can turn a port range like 25500-25600 into one container port, so this file lists every port on its own line:

| Ports | For |
| --- | --- |
| 8000 (TCP) | the panel |
| 25601 to 25650 (TCP) | Java servers, one port each (50 servers) |
| 19233 to 19282 (UDP and TCP) | Bedrock servers and the WaterdogPE proxy, two ports each (25 servers) |
| 8151 to 8156 (TCP) | web maps like BlueMap |

These ports start just above Crafty Controller's (25500 to 25600 and 19132 to 19232), so Rusty Panel and Crafty can both run on the same CasaOS box. Because they aren't Minecraft's usual 25565 and 19132, players type the port when they join, like `192.168.1.119:25601`.

The panel only gives new servers ports from this list, and warns you when a server's port isn't in it. For more servers, add port lines and widen `RUSTY_JAVA_PORTS` and `RUSTY_BEDROCK_PORTS` in the file to match. Servers and backups are kept in `/DATA/AppData/rusty-panel`.

Set the Web UI to `https://` and port 8000. In Minecraft, join with the CasaOS box's address, like `192.168.1.119:25601`, not `localhost`.

On Windows, use Docker Desktop and the steps below.

## Run it with Docker (Windows, Mac or Linux)

1. Install [Docker Desktop](https://www.docker.com/products/docker-desktop/).
2. Download this repo and open a terminal in its folder.
3. Run:

   ```
   docker compose up -d --build
   ```

4. Open https://localhost:8000 and create your admin account. The panel makes its own (self-signed) HTTPS certificate, like Crafty, so the browser warns you the first time: choose **Advanced**, then **Continue to localhost**.

Your servers, backups and settings are kept in a Docker volume called `rusty-data`. On Windows this is much faster than a normal folder, so servers install and start quicker. Open and download your files with the panel's **Files** and **Backups** tabs.

If you used an older Rusty Panel that kept everything in the `data` folder, the first start copies it into the volume for you. The panel's page shows the progress while it copies, and opens by itself when it's done. The `data` folder is left as it was, so you can delete it once everything works. To keep using the `data` folder instead, put `DATA_DIR=./data` in a `.env` file (see `.env.example`).

### Ports

Like Crafty, the panel opens wide port ranges, so you can run many servers:

| What | Ports |
| --- | --- |
| The panel | 8000 |
| Java servers | 25500 to 25600 (TCP). Covers 25565, Velocity's first-start port 25577 and RCON on 25575. |
| Bedrock servers | 19132 to 19232 (UDP and TCP). Each Bedrock server uses its port and the next one. Newer Bedrock servers also need TCP on their port. |
| Extra | 8100 to 8150 (TCP), for plugins with a web page like BlueMap (8100) or Dynmap (8123), and bots with a web page. |

New servers get a free port from these ranges, and the create window shows them. To change the ranges, copy `.env.example` to `.env`, edit the numbers and run `docker compose up -d`.

**Running next to Crafty**: Crafty's Docker setup takes 8443, 8123, 19132 (UDP) and 25500 to 25600, so both can't have the same ports at once. In `.env`, give Rusty Panel other ranges, for example `JAVA_PORTS=25601-25700`, `BEDROCK_PORTS=19300-19400` and `EXTRA_PORTS=8200-8250`, then change your servers' ports in **Config** to fit.

Friends on your network join with your PC's IP address and the server's port. To let people join from the internet, forward the port on your router.

### Update the panel

```
git pull
docker compose up -d --build
```

## Run it without Docker

You need [Rust](https://rustup.rs). Java is downloaded by the panel when a server needs it.

```
cargo run --release
```

Settings come from environment variables:

| Variable | Default | Meaning |
| --- | --- | --- |
| `RUSTY_PORT` | `8000` | Port for the web panel |
| `RUSTY_DATA` | `./data` | Folder for servers, backups and `panel.json` |
| `RUSTY_EXTENSIONS` | `on` | `off` starts the panel with every extension off |
| `JAVA_BIN` | `java` | The Java program used to run Java servers |

For bots, install Python 3 (with venv) for Python bots and a C compiler (`gcc`) for Rust ones. Bots are kept in their own folder on Linux only.

## Server types

| Type | Add-ons | Notes |
| --- | --- | --- |
| Paper, Purpur, Leaf | Plugins and data packs | Leaf comes from its GitHub releases. |
| Folia | Folia plugins | Only plugins made for Folia work. |
| Fabric, Quilt | Mods and data packs | Quilt and Forge run their installer the first time, so this takes a minute. |
| Forge, NeoForge | Mods and data packs | |
| Vanilla | Data packs | |
| Velocity | Proxy plugins | Players join the proxy, which sends them to your other servers. Pick the Paper, Purpur, Leaf or Folia servers behind it in Config; players join the first one and move with `/server name`. |
| Java + Bedrock | Plugins and data packs | Paper with Geyser, Floodgate, ViaVersion and ViaBackwards. Bedrock players join on the server's Bedrock port (UDP), Java players on its Java port. Geyser writes its settings on the first start, so restart the server once after that; Rusty Panel then sets the Bedrock port and Floodgate for you. Geyser needs an update for each new Minecraft version, so this type uses the newest Paper version Geyser works with (26.3 for now); Java players on newer versions still join through ViaVersion. |
| WaterdogPE | WaterdogPE plugins (.jar) | A proxy for Bedrock players. Pick the Bedrock servers behind it in Config; players join the first one and move with `/server name`. Rusty Panel writes its config.yml, and turns off the Xbox sign-in check on the servers behind it (the proxy does that check), so don't forward those servers' own ports. Its own settings (server list message, name, max players, Xbox sign-in check), who can use `/server` (everyone by default, or players you name), its plugins and config.yml itself (shown without its comment lines) are in its Config tab. Plugins: browse CloudburstMC's WaterdogPE list, download the .jar there and upload it. |
| PocketMine-MP | PocketMine plugins (.phar, API 5) | A Bedrock server written in PHP, made for plugins like minigames and factions; it has no mobs or full survival like Mojang's server. The original project ([pmmp](https://github.com/pmmp/PocketMine-MP)) stopped in July 2026 at Minecraft 26.30, so players on newer versions can't join it. Rusty Panel installs the version the [Axolotl-PM](https://github.com/axolotl-pm/PocketMine-MP) team keeps up to date, with the PHP it needs. It only takes players on the newest Minecraft, so press **Download and install latest** in Update Center after each Minecraft update. It uses its port (UDP and TCP) and the next one (UDP). If players can't join, put your PC's address in **Config > Public address**. For 64-bit PCs only (not ARM, like a Raspberry Pi). |
| BetterAltay | PocketMine plugins (.phar, API 3) | A Bedrock server written in PHP. Rusty Panel downloads BetterAltay.phar and the PHP it runs on. It follows Minecraft updates a little after Mojang. The Add-on store installs API 3 plugins from Poggit in one click. |
| Pumpkin | None from the store | Written in Rust and still early: many game features are missing. Java and Bedrock players can both join: it gets a Java port and a Bedrock port. Pick the latest release or the nightly build. |

## Velocity network

Press **Velocity network** on the dashboard, or under the **+** next to Servers in the menu. Rusty Panel then:

1. Downloads Velocity and two Paper servers (named Network, Lobby and Survival unless you change them).
2. Installs the plugins you tick, from Modrinth. LuckPerms, Maintenance, ViaVersion, ViaBackwards, EssentialsX, WorldEdit, WorldGuard and CoreProtect are ticked for you; Chunky is there too.
3. Connects them with Velocity's modern forwarding: it writes the servers in `velocity.toml`, makes the secret they share, and puts it in each Paper server's `config/paper-global.yml`.
4. Starts all three, if you leave that ticked.

Players join the proxy's port. The Paper servers only let in players who came through the proxy, so don't forward their ports. If a plugin has no build marked for your Minecraft version yet, Rusty Panel takes its newest one and says so in the Terminal.

To add more servers, open the proxy's **Config**, tick them under **Servers behind this proxy**, save, and restart the proxy and those servers. An untick puts a server back to checking Minecraft accounts itself.

LuckPerms keeps separate ranks on each server until you give all of them one shared database in its own config.

## Bots

Press **Create new bot**, pick the language, and start from the example or your own files (a .zip of the bot's folder, or its files). Rusty Panel installs what the bot needs in the bot's own folder:

| Language | What runs | Setup |
| --- | --- | --- |
| Python | `main.py` or `bot.py` | Installs `requirements.txt` in a virtual environment. |
| Node.js | The start script or main file in `package.json`, or `index.js` | Downloads Node.js, installs the libraries, and runs the build script if there is one (TypeScript). |
| Rust | Your Cargo project | Downloads Rust and builds it. The first build takes a few minutes. |
| Go | Your Go project | Downloads Go and builds it. |
| Java (.jar) | The .jar | None. |
| Other program | A Linux program or a `.sh` script | None. |

For Rust and Go you can also upload a program that's already built for Linux. To run another file, write it in the bot's **Config**. Languages are downloaded once, kept in `data/runtimes` and shared by all bots.

**Tokens** go in the bot's **Variables** tab, for example `DISCORD_TOKEN`, not in its code. The bot reads them from its environment. A value marked as a secret is never sent back to the browser, is hidden in the Terminal, and isn't in the bot's files or backups. Anyone who may change a bot's files could still make the bot print it another way, so give that permission only to people you trust.

**What a bot can reach**: its own folder and the internet. Rusty Panel uses Landlock, a part of the Linux kernel (5.13 and newer), to keep bots away from your servers' files, the panel's settings and other bots. If your system doesn't have it, the bot's page says so, and only admins can change bots' files. Bots can still open connections to your home network, so run only code you trust.

**A bot with a web page** gets a port in **Config** (from 8100 to 8150) and reads it from the `PORT` variable.

Only admins can create bots. Normal users can be given a bot like a server, with the same permissions.

## Link a server with your Discord

The panel signs in to Discord with a bot that you own. Nothing goes through another service. You do this once:

1. Open the [Discord Developer Portal](https://discord.com/developers/applications) and press **New Application**.
2. Open **Bot**, turn on **Message Content Intent**, and save. Without it, Discord messages can't show in the game.
3. Press **Reset Token** and copy the token.
4. In Rusty Panel, open a server's **Discord** tab, paste the token and save it.
5. Press **Add the bot to your Discord server** and pick your Discord.
6. Pick a channel and press **Link**. Do this step for each server. Several servers can share a channel.

You choose what is sent: game chat, Discord messages in the game, joins and leaves, and starts, stops and crashes. `!status` in the channel shows if the server is on and who's playing. Players can't ping people or roles in your Discord from the game.

The token is stored in `panel.json` and never shown again. Only admins can set up the link. Mojang's Bedrock server doesn't print chat in its console, so on Bedrock the link shows joins, leaves and status, and Discord messages in the game, but not game chat in Discord. Behind a Velocity proxy, link the Paper servers for chat.

## Extensions

Extensions add things to Rusty Panel itself, like greeting players, reacting to a crash, or a page with statistics. They aren't Minecraft plugins: those go in a server's **Add-ons** tab.

**Add one:** open **Extensions** (admins only), press **Add extension** and pick its .zip. The panel shows what it wants to do. Untick what you don't want to allow, pick the servers it gets, and press **Add and turn on**. Its settings, log, on/off switch and **Remove** are on the same page. To update it, add the new .zip.

**Make one:** press **Download the example** on the same page and change it, or read [docs/EXTENSIONS.md](docs/EXTENSIONS.md). The example's files are in [examples/extensions/player-greeter](examples/extensions/player-greeter). You only need some JavaScript.

**Is it safe?** An extension is someone else's program, so only add ones from people you trust. Each one runs in its own locked process and can only ask the panel for what you allowed. It never gets users, passwords, API keys, tokens, bots' secrets or the panel's settings, and it can't change files. Still, one that may send console commands can do anything on that server that the console can, and one that may read files can see passwords in plugin settings.

Set `RUSTY_EXTENSIONS=off` to start the panel with all extensions off. Extensions can't reach your home network; to allow one address there, set `RUSTY_EXTENSION_LOCAL_HOSTS=name.example.com` (commas between several).

## Java

Each Java server gets the Java its Minecraft version needs (Velocity and WaterdogPE use the image's Java 25): Java 25 for 26.1 and newer, 21 for 1.20.5 to 1.21.x, 17 for 1.18 to 1.20.4, and 8 for older versions. Java 25 comes with the Docker image. Rusty Panel downloads any other version (Eclipse Temurin from Adoptium) the first time a server needs it and keeps it in `data/java`. You can pick a version yourself in a server's **Config**.

## CurseForge

CurseForge works without a key out of the box: the panel goes through a free public proxy for the CurseForge API (`https://cfproxy.fly.dev`, run by a third party). It is shared by many people, so it can be slow, hit its limits or stop working, and CurseForge now asks for a key for some file downloads. You can change the proxy in **Panel settings > CurseForge**.

For the most reliable store, use your own free key: sign in at [console.curseforge.com](https://console.curseforge.com/), open **API keys**, copy your key and paste it in **Panel settings > CurseForge**. Your key is used instead of the proxy and is never shown again or sent to the browser.

Some CurseForge authors only allow downloads on the CurseForge site; for those, download the file there and use **Upload** in the add-on store.

## Notes

- If the Bedrock download fails, open the server's **Update Center**, download the **Ubuntu (Linux)** Bedrock server zip from [minecraft.net](https://www.minecraft.net/en-us/download/server/bedrock) and upload it there.

- On Windows, Docker Desktop reads and writes normal folders like `./data` through a slow bridge, so servers kept there install and start slowly. That's why the panel uses a Docker volume by default.
- Creating a server that runs Mojang's code (Java servers like Vanilla or Paper, and Bedrock Dedicated Server) asks you to accept the [Minecraft EULA](https://aka.ms/MinecraftEULA). PocketMine-MP, BetterAltay, Pumpkin, Velocity and WaterdogPE aren't Mojang's software, so they don't ask.
- Each user sees a disclaimer the first time they sign in (not an official Minecraft product, no warranty, the author isn't responsible for any loss, back up often) and accepts it once.
- Bedrock add-ons that need experiments (like Beta APIs) only work in a world that had those experiments on when it was made. Make the world in Minecraft with them on, then upload the world folder to `worlds/` in Files.
- Bedrock catalog entries must be public GitHub repos whose newest release has an `.mcaddon` or `.mcpack` file.
- The panel uses HTTPS with a self-signed certificate made on the first start. Opening the `http://` address sends you to `https://`. To get rid of the browser warning, add your own certificate (for example from Let's Encrypt) in **Panel settings > HTTPS**; it's used straight away. You can also set `RUSTY_TLS_CERT` and `RUSTY_TLS_KEY` to your own files, or `HTTPS=off` in `.env` for plain HTTP.

## Development

```
cargo test          # unit tests
cargo run           # panel on https://localhost:8000 (RUSTY_HTTPS=off for plain HTTP)
```

The web pages are plain HTML, CSS and JavaScript in `web/`, built into the binary. The API lives under `/api`.

GitHub Actions in this repo only run when started by hand (workflow_dispatch).

The panel and its servers run as the `rusty` user inside the container, not root. Files that an older version made as root are handed over on the first start. Set `RUSTY_RUN_AS_ROOT=yes` to keep running as root.

## Releasing a new version

1. Change `version` in `Cargo.toml`, add a section to `CHANGELOG.md`, run the tests, commit and push.
2. Build and push the Docker image: `docker build -t ayoubmcraft/rustypanel:latest .` then `docker push ayoubmcraft/rustypanel:latest`.
3. Change `version` in `public/version.json` in the rusty-panel-website repo (rusty-panel.vercel.app), and in `public/rusty-panel/version.json` on the ayoubcraft website for older panels, so panels show the update. Also change the version in `casaos-store/Apps/rusty-panel/docker-compose.yml`. When Geyser works with a newer Minecraft version, change `crossplay_max` there too (for example to `"26.4"`), and new Java + Bedrock servers use it without a new release.
4. Make a GitHub release: on the repo's **Releases** page, **Draft a new release**, tag `vX.Y.Z`, and paste that version's part of `CHANGELOG.md`.

## License

© 2026 Ayoub Jardak. Rusty Panel is free software under the **GNU General Public License, version 3 only** (GPL-3.0-only). See [LICENSE](LICENSE) for the full text.

You can use it, share it and change it. If you share a changed version, or the panel itself, you must share its source code under the same license. It comes with no warranty.

Versions up to 1.2.0 were released under the MIT license. Copies of those versions that people already have stay under MIT.

The bot starter code (`src/starters/`) and the example extension (`examples/extensions/player-greeter/`) are under the **MIT license** instead, so the bots and extensions you build from them can use any license you like, closed or open. Each folder has its own LICENSE file.
