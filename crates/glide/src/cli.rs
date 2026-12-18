use anyhow::Result;
use clap::{Parser, Subcommand};
use glide_core::{parse_combo, Action, MouseButton, Point, Target};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(name = "glide", version, about = "Open-source desktop agent")]
pub struct Cli {
    /// Print actions as JSON instead of executing them.
    #[arg(long, global = true)]
    pub dry_run: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Save a screenshot of the primary monitor as PNG.
    Shot {
        #[arg(short, long, default_value = "screenshot.png")]
        output: PathBuf,
        /// Downscale so the longest side is at most N pixels.
        #[arg(long)]
        max_side: Option<u32>,
    },
    /// Click at absolute screen coordinates.
    Click {
        x: i32,
        y: i32,
        #[arg(long)]
        right: bool,
        #[arg(long)]
        double: bool,
    },
    /// Type text.
    Type { text: String },
    /// Press a key combo, e.g. ctrl+s.
    Key { combo: String },
    /// Scroll vertically by DY (negative = up), optionally horizontally.
    Scroll {
        #[arg(allow_hyphen_values = true)]
        dy: i32,
        #[arg(long, default_value_t = 0, allow_hyphen_values = true)]
        dx: i32,
    },
}

impl Command {
    /// Converts an input command into an `Action`. `Shot` returns `None`.
    pub fn to_action(&self) -> Result<Option<Action>> {
        Ok(Some(match self {
            Command::Shot { .. } => return Ok(None),
            Command::Click {
                x,
                y,
                right,
                double,
            } => Action::Click {
                target: Target::Point(Point { x: *x, y: *y }),
                button: if *right {
                    MouseButton::Right
                } else {
                    MouseButton::Left
                },
                count: if *double { 2 } else { 1 },
            },
            Command::Type { text } => Action::Type { text: text.clone() },
            Command::Key { combo } => Action::Key {
                combo: parse_combo(combo)?,
            },
            Command::Scroll { dy, dx } => Action::Scroll {
                target: None,
                dx: *dx,
                dy: *dy,
            },
        }))
    }
}
