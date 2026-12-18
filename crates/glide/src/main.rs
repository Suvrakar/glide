mod cli;

use anyhow::{Context, Result};
use clap::Parser;
use cli::{Cli, Command};
use glide_capture::{Capturer, XcapCapturer};
use glide_input::{EnigoDriver, InputDriver};

fn main() -> Result<()> {
    let cli = Cli::parse();

    if let Command::Shot { output, max_side } = &cli.command {
        if cli.dry_run {
            println!(
                "{}",
                serde_json::json!({ "type": "shot", "output": output, "max_side": max_side })
            );
            return Ok(());
        }
        let screen = XcapCapturer
            .capture_primary()
            .context("screen capture failed")?;
        let mut frame = screen.frame;
        if let Some(n) = max_side {
            frame = frame.downscale_to_max(*n);
        }
        std::fs::write(output, frame.to_png()?)
            .with_context(|| format!("writing {}", output.display()))?;
        println!(
            "saved {} ({}x{})",
            output.display(),
            frame.width,
            frame.height
        );
        return Ok(());
    }

    let action = cli
        .command
        .to_action()?
        .expect("non-shot commands produce an action");
    if cli.dry_run {
        println!("{}", serde_json::to_string(&action)?);
        return Ok(());
    }
    EnigoDriver::new()?.perform(&action)?;
    Ok(())
}
