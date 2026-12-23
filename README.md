# Rusty Panel

A web panel for running Minecraft servers, written in Rust. It runs **Java** and **Bedrock** servers side by side, in the style of Crafty Controller.

## Features

- **Dashboard** with host CPU and memory, every server's status, players, CPU and memory, and start/stop buttons.
- **Create servers** for Java (Paper or Vanilla, downloaded for you, or your own jar) and Bedrock (Mojang's Bedrock Dedicated Server, downloaded for you).
- **Start, stop, restart and kill**, with a clean save-and-stop when the panel or Docker shuts down.
- **Live console** in the browser, with command history (arrow keys).
- **Players**: who's online, kick, op, ban (Java), whitelist or allowlist, and the ops, ban and whitelist lists.
- **File manager**: browse, edit text files (Ctrl+S saves), upload by drag and drop, download, rename, delete, new files and folders.
- **Backups**: zip the whole server (the server is told to save first), download, restore and delete.
- **Built-in add-on store**:
  - Java: search and install plugins and data packs from [Modrinth](https://modrinth.com), matched to your server's version and type.
  - Bedrock: a catalog of add-ons from GitHub releases (admins can add more), plus upload of `.mcaddon` and `.mcpack` files. Packs are unpacked and turned on for the world automatically.
- **Config**: name, port, memory, Java arguments, start-with-panel, a `server.properties` editor and one-click software updates.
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
| Java servers | 25565 to 25575 (TCP) |
| Bedrock servers | 19132 to 19141 (UDP). Each Bedrock server uses its port and the next one. |

Pick server ports inside these ranges, or add more ranges in `docker-compose.yml`. Friends on your network join with your PC's IP address and the server's port. To let people join from the internet, forward the port on your router.

### Update the panel

```
git pull
docker compose up -d --build
```

## Run it without Docker

You need [Rust](https://rustup.rs) and, for Java servers, Java 21.

```
cargo run --release
```

Settings come from environment variables:

| Variable | Default | Meaning |
| --- | --- | --- |
| `RUSTY_PORT` | `8000` | Port for the web panel |
| `RUSTY_DATA` | `./data` | Folder for servers, backups and `panel.json` |
| `JAVA_BIN` | `java` | The Java program used to run Java servers |

## Notes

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
