// Player Greeter: an example extension for Rusty Panel. Change it and make it your own.
// GUIDE.md explains everything `panel` can do.

const { firstTime, welcomeBack, tips, tipMinutes } = panel.settings;

// Visits are kept for each server: { "Ayub": { count: 3, last: 1767110400 } }
const visits = (serverId) => panel.storage.get("visits:" + serverId, {});

panel.on("join", (e) => {
  const all = visits(e.server.id);
  const count = (all[e.player]?.count ?? 0) + 1;
  all[e.player] = { count, last: e.time };
  panel.storage.set("visits:" + e.server.id, all);

  const text = (count === 1 ? firstTime : welcomeBack).replaceAll("{player}", e.player).replaceAll("{visits}", count);
  if (text) panel.servers.command(e.server.id, "say " + text);
  panel.log(`${e.player} joined ${e.server.name} (visit ${count})`);
});

// A tip in the chat every few minutes, on servers where someone is playing.
const list = tips.split("\n").map((t) => t.trim()).filter(Boolean);
if (tipMinutes > 0 && list.length) {
  let next = 0;
  panel.every(tipMinutes * 60, () => {
    const tip = list[next++ % list.length];
    for (const s of panel.servers.list()) {
      if (s.status === "running" && s.players.length) panel.servers.command(s.id, "say " + tip);
    }
  });
}

// What page.html asks for with panel.call("visits").
panel.page.on("visits", () =>
  panel.servers.list().map((s) => ({
    name: s.name,
    players: Object.entries(visits(s.id)).map(([name, v]) => ({ name, ...v })).sort((a, b) => b.count - a.count),
  })));

// Only admins can clear the list. The second value says who has the page open.
panel.page.on("clear", (_, user) => {
  if (!user.admin) throw new Error("Only an admin can clear the visits.");
  for (const key of panel.storage.keys()) panel.storage.remove(key);
});
