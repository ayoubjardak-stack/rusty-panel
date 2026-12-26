# Changelog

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
