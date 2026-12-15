use clap::{Parser, ValueEnum};
use mifit_exporter::{
    Client, Error, Format, Result, Session, export_dir, login_with_credentials,
    login_with_xiaomi_token, save_env, write_readings,
};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

#[derive(Clone, Copy, ValueEnum)]
enum OutputFormat {
    Csv,
    Json,
}

impl From<OutputFormat> for Format {
    fn from(value: OutputFormat) -> Self {
        match value {
            OutputFormat::Csv => Format::Csv,
            OutputFormat::Json => Format::Json,
        }
    }
}

#[derive(Parser)]
#[command(name = "mifit-exporter", version, about)]
struct Cli {
    #[arg(long, env = "MIFIT_EMAIL")]
    username: Option<String>,

    #[arg(long, env = "MIFIT_PASSWORD", hide_env_values = true)]
    password: Option<String>,

    #[arg(long, env = "MIFIT_TOKEN", hide_env_values = true)]
    token: Option<String>,

    #[arg(long, env = "MIFIT_XIAOMI_TOKEN", hide_env_values = true)]
    xiaomi_token: Option<String>,

    #[arg(long, env = "MIFIT_HOST")]
    host: Option<String>,

    #[arg(long, env = "MIFIT_DEVICE_ID")]
    device_id: Option<String>,

    #[arg(long, default_value = "DE")]
    country: String,

    #[arg(long)]
    member: Option<String>,

    #[arg(long)]
    list_members: bool,

    #[arg(long)]
    daily: bool,

    #[arg(long, value_enum, default_value_t = OutputFormat::Csv)]
    format: OutputFormat,

    #[arg(long)]
    out: Option<PathBuf>,

    #[arg(long)]
    save_env: Option<PathBuf>,
}

fn prompt_line(label: &str) -> Result<String> {
    eprint!("{label}");
    io::stderr().flush()?;
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim().to_owned())
}

async fn load_session(http: &reqwest::Client, cli: &Cli) -> Result<(Session, bool)> {
    if let Some(token) = &cli.token {
        let session = Session::from_token(
            token,
            cli.host.clone(),
            cli.xiaomi_token.clone(),
            cli.device_id.clone(),
        )?;
        return Ok((session, false));
    }
    if let Some(xiaomi_token) = &cli.xiaomi_token {
        let session =
            login_with_xiaomi_token(http, xiaomi_token, cli.device_id.clone(), &cli.country)
                .await?;
        return Ok((session, true));
    }
    let username = match &cli.username {
        Some(v) if !v.is_empty() => v.clone(),
        _ => prompt_line("Xiaomi email or phone: ")?,
    };
    let password = match &cli.password {
        Some(v) if !v.is_empty() => v.clone(),
        _ => prompt_line("Xiaomi password: ")?,
    };
    let session = login_with_credentials(
        http,
        &username,
        &password,
        cli.device_id.clone(),
        &cli.country,
        |target| prompt_line(&format!("Xiaomi 2FA code sent to {target}: ")),
    )
    .await?;
    Ok((session, true))
}

async fn fetch_for_session(
    http: &reqwest::Client,
    session: Session,
    cli: &Cli,
) -> Result<(Client, i64)> {
    let client = Client::new(http.clone(), session);
    if cli.list_members {
        return Ok((client, -1));
    }
    let member_id = if let Some(name) = &cli.member {
        let members = client.family_members().await?;
        members
            .into_iter()
            .find(|m| m.nickname == *name)
            .map(|m| m.id)
            .ok_or_else(|| Error::MemberNotFound(name.clone()))?
    } else {
        -1
    };
    Ok((client, member_id))
}

async fn run(cli: Cli) -> Result<()> {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()?;

    let (mut session, mut refreshed) = load_session(&http, &cli).await?;
    let (mut client, mut member_id) = match fetch_for_session(&http, session.clone(), &cli).await {
        Ok(pair) => pair,
        Err(Error::Unauthorized) if !refreshed => {
            if let Some(xiaomi_token) = &cli.xiaomi_token {
                session = login_with_xiaomi_token(
                    &http,
                    xiaomi_token,
                    cli.device_id.clone(),
                    &cli.country,
                )
                .await?;
                refreshed = true;
                fetch_for_session(&http, session.clone(), &cli).await?
            } else {
                return Err(Error::Unauthorized);
            }
        }
        Err(err) => return Err(err),
    };

    if cli.list_members {
        let members = client.family_members().await?;
        for member in members {
            println!("{}\t{}", member.id, member.nickname);
        }
        if refreshed && let Some(env_path) = &cli.save_env {
            save_env(env_path, &session)?;
        }
        return Ok(());
    }

    let readings = match client.readings(member_id).await {
        Ok(rows) => rows,
        Err(Error::Unauthorized) if !refreshed => {
            if let Some(xiaomi_token) = &cli.xiaomi_token {
                session = login_with_xiaomi_token(
                    &http,
                    xiaomi_token,
                    cli.device_id.clone(),
                    &cli.country,
                )
                .await?;
                let pair = fetch_for_session(&http, session.clone(), &cli).await?;
                client = pair.0;
                member_id = pair.1;
                client.readings(member_id).await?
            } else {
                return Err(Error::Unauthorized);
            }
        }
        Err(err) => return Err(err),
    };

    if let Some(env_path) = &cli.save_env {
        save_env(env_path, &session)?;
    }

    let format = Format::from(cli.format);
    if let Some(dir) = &cli.out {
        let days = export_dir(dir, &readings, format)?;
        eprintln!(
            "Exported {} readings ({} days) to {}",
            readings.len(),
            days,
            dir.display()
        );
    } else {
        let stdout = io::stdout();
        write_readings(stdout.lock(), &readings, cli.daily, format)?;
    }
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
