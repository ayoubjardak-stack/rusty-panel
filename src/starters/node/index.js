// A small Discord bot, made by Rusty Panel. Change it any way you like.
// Put your bot's token in the Variables tab as DISCORD_TOKEN, then press Start.
const { Client, Events, GatewayIntentBits } = require("discord.js");

const token = process.env.DISCORD_TOKEN;
if (!token) {
  console.log("No token yet. Open the Variables tab, fill in DISCORD_TOKEN and press Start again.");
  process.exit(0);
}

const client = new Client({ intents: [GatewayIntentBits.Guilds] });

client.once(Events.ClientReady, async (c) => {
  console.log(`Signed in as ${c.user.tag}, in ${c.guilds.cache.size} Discord server(s).`);
  await c.application.commands.set([{ name: "ping", description: "Check that the bot is awake" }]);
});

client.on(Events.InteractionCreate, async (i) => {
  if (i.isChatInputCommand() && i.commandName === "ping") await i.reply(`Pong! ${Math.round(client.ws.ping)} ms`);
});

process.on("SIGINT", () => client.destroy().finally(() => process.exit(0)));

client.login(token).catch((e) => {
  if (e.code !== "TokenInvalid") throw e;
  console.log("Discord didn't accept the token. Copy it again from the Discord Developer Portal into Variables.");
  process.exit(0);
});
