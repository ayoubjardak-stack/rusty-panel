# Rusty Panel

A web panel for running Minecraft servers, written in Rust. It runs **Java** and **Bedrock** servers side by side, in the style of Crafty Controller.

## Features

- **Dashboard** with host CPU and memory, every server's status, players, CPU and memory, and start/stop buttons.
- **Create servers**, downloaded and set up for you:
  - Java plugins: Paper, Purpur, Leaf, Folia
  - Java mods: Fabric, Quilt, Forge, NeoForge
  - Vanilla, the Velocity proxy, and Pumpkin (a Java Edition server written in Rust, still experimental)
  - Your own server jar
  - Bedrock: Mojang's Bedrock Dedicated Server
- **Server details** like Crafty: status, start time, uptime, CPU, memory, players, version and type.
- **Schedules**: restart, start, stop, back up or send commands every few minutes, hours or days, with the next run shown and an on/off switch.
- **Metrics**: CPU, memory and player graphs for the last hour, 6 hours or day.
- **Crash detection**: a server that crashes is restarted (at most 3 times in 10 minutes). Exit codes you list count as a normal stop.
- **Public status page** at `/#/status` for the servers you choose.
- **Start, stop, restart and kill**, with a clean save-and-stop when the panel or Docker shuts down.
- **Live console** in the browser, with command history (arrow keys).
- **Players**: who's online, kick, op, ban (Java), whitelist or allowlist, and the ops, ban and whitelist lists.
- **File manager**: browse, edit text files (Ctrl+S saves), upload by drag and drop, download, rename, delete, new files and folders.
- **Backups**: zip the whole server (the server is told to save first), download, restore and delete.
- **Built-in add-on store**:
  - Java: plugins and data packs from [Modrinth](https://modrinth.com) and [CurseForge](https://www.curseforge.com/minecraft), matched to your server's version.
  - Bedrock: add-ons, texture packs and maps from CurseForge, a catalog of add-ons from GitHub releases (admins can add more), and upload of `.mcaddon`, `.mcpack` and `.mcworld` files. Packs are unpacked and turned on for the world automatically.
- **Update Center**: change the Java version, get the newest Bedrock server, or upload server files yourself (a Bedrock server zip from minecraft.net, or any server jar).
- **Config**: name, port, memory, Java arguments, start command, stop command, autostart delay, shutdown timeout, ignored crash exit codes, old log cleanup, auto start, crash detection, total player count, public status page and a `server.properties` editor.
- **Panel settings**: panel name, dark or light theme, accent colour, memory for new servers, how many backups to keep, the CurseForge API key and the Bedrock catalog.
- **Users and logins**: admin and user roles, per-server access for users, password changes. Passwords are stored with Argon2.

## Run it with Docker (Windows, Mac or Linux)

1. Install [Docker Desktop](https://www.docker.com/products/docker-desktop/).
2. Download this repo and open a terminal in its folder.
3. Run:

   ```
   docker compose up -d --build
   ```

4. Open http://localhost:8000 and create your admin account.

Your servers, backups and settings are kept in the `data` folder next to `docker-compose.yml`.

### Ports

| What | Ports |
| --- | --- |
| The panel | 8000 |
| Java servers | 25565 to 25577 (TCP). Velocity uses 25577 on its first start. |
| Bedrock servers | 19132 to 19141 (UDP). Each Bedrock server uses its port and the next one. |

Pick server ports inside these ranges, or add more ranges in `docker-compose.yml`. Friends on your network join with your PC's IP address and the server's port. To let people join from the internet, forward the port on your router.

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
| Pumpkin | None from the store | Written in Rust and still early: many game features are missing. Pick the latest release or the nightly build. |

## Java

Each Java server gets the Java its Minecraft version needs: Java 25 for 26.1 and newer, 21 for 1.20.5 to 1.21.x, 17 for 1.18 to 1.20.4, and 8 for older versions. Java 25 comes with the Docker image. Rusty Panel downloads any other version (Eclipse Temurin from Adoptium) the first time a server needs it and keeps it in `data/java`. You can pick a version yourself in a server's **Config**.

## CurseForge

CurseForge needs a free API key. Sign in at [console.curseforge.com](https://console.curseforge.com/), open **API keys**, copy your key and paste it in **Panel settings > CurseForge**. Some CurseForge authors only allow downloads on the CurseForge site; for those, download the file there and use **Upload** in the add-on store.

## Notes

- If the Bedrock download fails, open the server's **Update Center**, download the **Ubuntu (Linux)** Bedrock server zip from [minecraft.net](https://www.minecraft.net/en-us/download/server/bedrock) and upload it there.

- Creating a server asks you to accept the [Minecraft EULA](https://aka.ms/MinecraftEULA).
- Bedrock add-ons that need experiments (like Beta APIs) only work in a world that had those experiments on when it was made. Make the world in Minecraft with them on, then upload the world folder to `worlds/` in Files.
- Bedrock catalog entries must be public GitHub repos whose newest release has an `.mcaddon` or `.mcpack` file.
- The panel serves plain HTTP. If you open it to the internet, put it behind a reverse proxy with HTTPS.

## Development

```
cargo test          # unit tests
cargo run           # panel on http://localhost:8000
```

The web pages are plain HTML, CSS and JavaScript in `web/`, built into the binary. The API lives under `/api`.

GitHub Actions in this repo only run when started by hand (workflow_dispatch).

## License

MIT
