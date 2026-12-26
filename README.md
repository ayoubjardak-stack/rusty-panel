<p align="center"><img src="web/logo.svg" width="112" alt="Rusty Panel icon"></p>

# Rusty Panel

Website: https://rusty-panel.vercel.app · What's new: [CHANGELOG.md](CHANGELOG.md)

A web panel for running Minecraft servers, written in Rust. It runs **Java** and **Bedrock** servers side by side, in the style of Crafty Controller.

## Features

- **Dashboard** with host CPU and memory, every server's status, players, CPU and memory, and start/stop buttons.
- **Create servers**, downloaded and set up for you:
  - Java plugins: Paper, Purpur, Leaf, Folia
  - Java mods: Fabric, Quilt, Forge, NeoForge
  - Java + Bedrock (crossplay): a Paper server with Geyser, Floodgate, ViaVersion and ViaBackwards added for you, so Bedrock players and older Java versions can join. It gets a Java port and a Bedrock port.
  - Vanilla, the Velocity proxy, and Pumpkin (a server written in Rust that Java and Bedrock players can both join on two ports, still experimental)
  - Your own server jar
  - Bedrock: Mojang's Bedrock Dedicated Server, and BetterAltay (a PHP Bedrock server that runs PocketMine plugins)
  - WaterdogPE: a proxy that joins Bedrock servers behind one address, with /server to switch
- **Server details** like Crafty: status, start time, uptime, CPU, memory, players, version and type.
- **Schedules**: restart, start, stop, back up or send commands every few minutes, hours or days, or once after a delay, with the next run shown and an on/off switch. Players can get a 30 second warning first.
- **Quick timers**: one click for "Restart every 24 hours", "Stop in 5 minutes", "Back up every day" and more, from the **Timers** button or the Schedule tab.
- **Fast installs**: downloads stream with a big buffer and show their speed in MB/s, the Bedrock server unpacks on several threads with a file count as it goes, and a **Cancel** button stops an install.
- **Metrics**: CPU, memory and player graphs for the last hour, 6 hours or day.
- **Crash detection**: a server that crashes is restarted (at most 3 times in 10 minutes). Exit codes you list count as a normal stop.
- **Public status page** at `/#/status` for the servers you choose.
- **Start, stop, restart and kill**, with a clean save-and-stop when the panel or Docker shuts down.
- **Live console** in the browser, with command history (arrow keys).
- **Players**: who's online, kick, op, ban (Java), whitelist or allowlist, and the ops, ban and whitelist lists. The **Operators** box works for Java, Bedrock and BetterAltay, and names with spaces work. On Bedrock you can add players who are offline: Rusty Panel keeps the list and makes them op again each time they join, so op stays even behind a WaterdogPE proxy, where Bedrock gets no Xbox ID and can't save it.
- **File manager**: browse, edit text files (Ctrl+S saves), upload by drag and drop, download, rename, delete, new files and folders.
- **Backups**: zip the whole server (the server is told to save first), download, restore and delete.
- **Built-in add-on store**:
  - Java: plugins and data packs from [Modrinth](https://modrinth.com) and [CurseForge](https://www.curseforge.com/minecraft), matched to your server's version.
  - Bedrock: add-ons, texture packs and maps from CurseForge (the default source), a catalog of add-ons from GitHub releases (admins can add more), [Vatonage](https://vatonage.com) to browse (you download on their site, then upload here), and upload of `.mcaddon`, `.mcpack` and `.mcworld` files. Packs are unpacked and turned on for the world automatically.
  - An **Installed** tab with each add-on's icon, real name (from its language file, without colour codes) and version, the behavior and resource halves shown as one add-on, and tick boxes to remove several at once.
- **Update Center**: change the Java version, get the newest Bedrock server, or upload server files yourself (a Bedrock server zip from minecraft.net, or any server jar).
- **Config**: name, port, memory, Java arguments, start command, stop command, autostart delay, shutdown timeout, ignored crash exit codes, old log cleanup, auto start, crash detection, total player count, public status page and a `server.properties` editor.
- **Webhooks**: messages in Discord, or any app that takes JSON webhooks, when a server starts, stops, crashes, makes a backup or gets updated, or a player joins or leaves. Each webhook can be for some servers or all, and has a Test button.
- **Import a server**: bring in a server you already have, like one from Crafty, from a zip of its folder or from a folder you copy into `data` next to `docker-compose.yml`.
- **Clone a server**: copy a stopped server with its worlds, config and schedules onto a new port.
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
| Extra | 8100 to 8150 (TCP), for plugins with a web page like BlueMap (8100) or Dynmap (8123). |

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
| `JAVA_BIN` | `java` | The Java program used to run Java servers |

## Server types

| Type | Add-ons | Notes |
| --- | --- | --- |
| Paper, Purpur, Leaf | Plugins and data packs | Leaf comes from its GitHub releases. |
| Folia | Folia plugins | Only plugins made for Folia work. |
| Fabric, Quilt | Mods and data packs | Quilt and Forge run their installer the first time, so this takes a minute. |
| Forge, NeoForge | Mods and data packs | |
| Vanilla | Data packs | |
| Velocity | Proxy plugins | Players join the proxy, which sends them to your other servers. |
| Java + Bedrock | Plugins and data packs | Paper with Geyser, Floodgate, ViaVersion and ViaBackwards. Bedrock players join on the server's Bedrock port (UDP), Java players on its Java port. Geyser writes its settings on the first start, so restart the server once after that; Rusty Panel then sets the Bedrock port and Floodgate for you. Geyser needs an update for each new Minecraft version, so this type uses the newest Paper version Geyser works with (26.3 for now); Java players on newer versions still join through ViaVersion. |
| WaterdogPE | WaterdogPE plugins (.jar) | A proxy for Bedrock players. Pick the Bedrock servers behind it in Config; players join the first one and move with `/server name`. Rusty Panel writes its config.yml, and turns off the Xbox sign-in check on the servers behind it (the proxy does that check), so don't forward those servers' own ports. Its own settings (server list message, name, max players, Xbox sign-in check), who can use `/server` (everyone by default, or players you name), its plugins and config.yml itself (shown without its comment lines) are in its Config tab. Plugins: browse CloudburstMC's WaterdogPE list, download the .jar there and upload it. |
| BetterAltay | PocketMine plugins (.phar, API 3) | A Bedrock server written in PHP. Rusty Panel downloads BetterAltay.phar and the PHP it runs on. It follows Minecraft updates a little after Mojang. The Add-on store installs API 3 plugins from Poggit in one click. |
| Pumpkin | None from the store | Written in Rust and still early: many game features are missing. Java and Bedrock players can both join: it gets a Java port and a Bedrock port. Pick the latest release or the nightly build. |

## Java

Each Java server gets the Java its Minecraft version needs (Velocity and WaterdogPE use the image's Java 25): Java 25 for 26.1 and newer, 21 for 1.20.5 to 1.21.x, 17 for 1.18 to 1.20.4, and 8 for older versions. Java 25 comes with the Docker image. Rusty Panel downloads any other version (Eclipse Temurin from Adoptium) the first time a server needs it and keeps it in `data/java`. You can pick a version yourself in a server's **Config**.

## CurseForge

CurseForge works without a key out of the box: the panel goes through a free public proxy for the CurseForge API (`https://cfproxy.fly.dev`, run by a third party). It is shared by many people, so it can be slow, hit its limits or stop working, and CurseForge now asks for a key for some file downloads. You can change the proxy in **Panel settings > CurseForge**.

For the most reliable store, use your own free key: sign in at [console.curseforge.com](https://console.curseforge.com/), open **API keys**, copy your key and paste it in **Panel settings > CurseForge**. Your key is used instead of the proxy and is never shown again or sent to the browser.

Some CurseForge authors only allow downloads on the CurseForge site; for those, download the file there and use **Upload** in the add-on store.

## Notes

- If the Bedrock download fails, open the server's **Update Center**, download the **Ubuntu (Linux)** Bedrock server zip from [minecraft.net](https://www.minecraft.net/en-us/download/server/bedrock) and upload it there.

- On Windows, Docker Desktop reads and writes normal folders like `./data` through a slow bridge, so servers kept there install and start slowly. That's why the panel uses a Docker volume by default.
- Creating a server that runs Mojang's code (Java servers like Vanilla or Paper, and Bedrock Dedicated Server) asks you to accept the [Minecraft EULA](https://aka.ms/MinecraftEULA). BetterAltay, Pumpkin, Velocity and WaterdogPE aren't Mojang's software, so they don't ask.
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

MIT, © 2026 Ayoub Jardak. See [LICENSE](LICENSE).
