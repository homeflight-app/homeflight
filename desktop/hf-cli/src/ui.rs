//! Plain text for people, JSON for scripts (`--json`), and the `y` a confirmation waits for.

use std::io::{self, Write};

use serde_json::Value;

/// Where the output goes: stdout for the answer in `--json`, stderr for everything else.
#[derive(Debug, Clone)]
pub struct Ui {
    /// `--json`.
    pub json: bool,
}

impl Ui {
    /// A line of progress, or a question's context.
    pub fn say(&self, line: impl core::fmt::Display) {
        if self.json {
            eprintln!("{line}");
        } else {
            println!("{line}");
        }
        flush();
    }

    /// The command's answer: `value` as JSON, or `text` for people.
    pub fn result(&self, value: &Value, text: impl core::fmt::Display) {
        if self.json {
            println!("{value}");
        } else {
            println!("{text}");
        }
        flush();
    }
}

impl hf_core::report::Report for Ui {
    fn say(&self, line: &str) {
        Ui::say(self, line);
    }

    fn result(&self, value: &Value, text: &str) {
        Ui::result(self, value, text);
    }
}

/// Asks the user to type `y`. Anything else, an end of input or an error is no.
pub fn confirm(prompt: &str) -> bool {
    print!("{prompt} [y/N] ");
    flush();
    let mut line = String::new();
    if io::stdin().read_line(&mut line).is_err() {
        return false;
    }
    matches!(line.trim(), "y" | "Y" | "yes")
}

/// The link and the code must be visible before the command blocks on the peer.
fn flush() {
    let _ = io::stdout().flush();
}
