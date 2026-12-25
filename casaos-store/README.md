# Rusty Panel AppStore for CasaOS

The source of the CasaOS app store with Rusty Panel. CasaOS reads it from:

```
https://rusty-panel.vercel.app/casaos-store.zip
```

In CasaOS, open the **App Store**, paste that address in the box next to **Add**, press **Add**, then install **Rusty Panel** from **Gaming**. If you added Rusty Panel before as a custom app, uninstall that one first, or CasaOS says port 8000 is in use.

- `Apps/rusty-panel/docker-compose.yml`: the app. Same image, ports (one per line), environment and volume as `casaos.yml` in the repo root, plus the store details (`x-casaos`).
- `category-list.json`, `recommend-list.json`: the store's category and featured app.

The zip is built from the same files in the website repo (rusty-panel-website, `casaos-store/`, with `scripts/build-casaos-store.py`). When the ports or the app change, change `casaos.yml`, this folder and the website's copy together, and change `version`, `update_at` and `release_notes` in the compose file.

Rusty Panel is not an official Minecraft product. It is not approved by or associated with Mojang or Microsoft.
