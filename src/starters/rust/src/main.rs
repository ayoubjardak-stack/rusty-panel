// A small Discord bot, made by Rusty Panel. Change it any way you like.
// Put your bot's token in the Variables tab as DISCORD_TOKEN, then press Start.
use serenity::all::{
    async_trait, Client, Command, Context, CreateCommand, CreateInteractionResponse, CreateInteractionResponseMessage,
    EventHandler, GatewayIntents, Interaction, Ready,
};

struct Handler;

#[async_trait]
impl EventHandler for Handler {
    async fn ready(&self, ctx: Context, ready: Ready) {
        println!("Signed in as {}, in {} Discord server(s).", ready.user.name, ready.guilds.len());
        let ping = CreateCommand::new("ping").description("Check that the bot is awake");
        if let Err(e) = Command::create_global_command(&ctx.http, ping).await {
            println!("Couldn't add the /ping command: {e}");
        }
    }

    async fn interaction_create(&self, ctx: Context, interaction: Interaction) {
        if let Interaction::Command(cmd) = interaction {
            if cmd.data.name == "ping" {
                let msg = CreateInteractionResponseMessage::new().content("Pong!");
                if let Err(e) = cmd.create_response(&ctx.http, CreateInteractionResponse::Message(msg)).await {
                    println!("Couldn't answer: {e}");
                }
            }
        }
    }
}

#[tokio::main]
async fn main() {
    let token = std::env::var("DISCORD_TOKEN").unwrap_or_default();
    if token.is_empty() {
        println!("No token yet. Open the Variables tab, fill in DISCORD_TOKEN and press Start again.");
        return;
    }
    let mut client = match Client::builder(&token, GatewayIntents::GUILDS).event_handler(Handler).await {
        Ok(c) => c,
        Err(e) => return println!("Couldn't sign in to Discord: {e}"),
    };
    let shards = client.shard_manager.clone();
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        shards.shutdown_all().await;
    });
    if let Err(e) = client.start().await {
        println!("The bot stopped: {e}");
    }
}
