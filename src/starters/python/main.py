# A small Discord bot, made by Rusty Panel. Change it any way you like.
# Put your bot's token in the Variables tab as DISCORD_TOKEN, then press Start.
import os
import sys

import discord
from discord import app_commands

token = os.environ.get("DISCORD_TOKEN", "")
if not token:
    print("No token yet. Open the Variables tab, fill in DISCORD_TOKEN and press Start again.")
    sys.exit(0)


class Bot(discord.Client):
    def __init__(self):
        super().__init__(intents=discord.Intents.default())
        self.tree = app_commands.CommandTree(self)

    async def setup_hook(self):
        await self.tree.sync()

    async def on_ready(self):
        print(f"Signed in as {self.user}, in {len(self.guilds)} Discord server(s).")


bot = Bot()


@bot.tree.command(description="Check that the bot is awake")
async def ping(interaction: discord.Interaction):
    await interaction.response.send_message(f"Pong! {round(bot.latency * 1000)} ms")


try:
    bot.run(token, log_handler=None)
except discord.LoginFailure:
    print("Discord didn't accept the token. Copy it again from the Discord Developer Portal into Variables.")
    sys.exit(0)
