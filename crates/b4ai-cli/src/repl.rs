//! Interactive terminal browsing, mostly for developing and debugging.

use std::sync::Arc;

use anyhow::{Context, Result, bail};
use b4ai_core::{Action, Backend, Mode, Screen, Screenshots, ShotOptions};
use b4ai_guard::TerminalApprover;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::BrowserArgs;

pub(crate) const HELP: &str = "\
commands:
  go <url>              open a page
  click <n>             click element [n]
  type <n> <text>       type into element [n]
  submit <n> <text>     type, then press Enter
  select <n> <option>   choose a dropdown option
  upload <n> <file>...  choose files in an upload field (asks first);
                        quote paths with spaces: \"my file.pdf\"
  press <key>           Enter, Tab, Escape, ArrowDown...
  scroll [up|down|top|bottom]
  back | forward | reload
  login                 log in to this page's site with its saved login
                        (b4ai logins add); asks first
  tab <n>               switch to tab n
  closetab [n]          close tab n (default: this one)
  snap [auto|full|act|read|extract]  set the view for this session
  wait <visible|hidden|enabled> <CSS selector>  wait up to 10 seconds
  wait <text|url> <substring>                  wait for text or URL
  batch [{\"type\":\"click\",\"id\":1},{\"type\":\"press\",\"key\":\"Tab\"}]
                        up to 10 click, type, select, press or scroll steps
  shot [phone|tablet|desktop|WIDTH] [full] [file.jpg]
                        save a screenshot (full: the whole page)
  save <name>           save the steps so far as a script (b4ai run <name>)
  quit";

pub async fn run(args: &BrowserArgs, url: Option<String>) -> Result<()> {
    let mut s = args.start(Arc::new(TerminalApprover)).await?;
    eprintln!("{HELP}\n");
    if let Some(url) = url {
        match s.act(Action::Navigate { url }).await {
            Ok(out) => println!("{out}"),
            Err(e) => eprintln!("error: {e:#}"),
        }
    }
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    loop {
        eprint!("b4ai> ");
        tokio::io::stderr().flush().await.ok();
        let Some(line) = lines.next_line().await? else { break };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if matches!(line, "quit" | "exit" | "q") {
            break;
        }
        let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
        let rest = rest.trim();
        let result = match cmd {
            "help" | "?" => Ok(HELP.to_string()),
            "login" => match b4ai_vault::Vault::open().and_then(|v| v.unlock(b4ai_vault::passphrase)) {
                Ok(vault) => crate::script::log_in(&mut s, &vault).await,
                Err(e) => Err(e),
            },
            "snap" => match rest.parse::<Mode>() {
                Ok(m) => {
                    let out = s.observe(m).await;
                    if out.is_ok() {
                        s.session.set_mode(m);
                    }
                    out
                }
                Err(e) => Err(e),
            },
            "save" => crate::script::save_named(rest, &s.steps),
            "wait" => {
                let (kind, value) = rest.split_once(' ').unwrap_or((rest, ""));
                crate::mcp::wait(&mut s, kind, value, 10_000).await
            }
            "batch" => {
                match serde_json::from_str(rest).map_err(anyhow::Error::from).and_then(crate::mcp::batch_actions) {
                    Ok(steps) => s.batch(&steps).await,
                    Err(e) => Err(e),
                }
            }
            "shot" => match shot_args(rest) {
                Ok((opts, file)) => match s.session.backend.screenshot(&opts).await {
                    Ok(shots) => save_shots(&file, &shots),
                    Err(e) => Err(e),
                },
                Err(e) => Err(e),
            },
            _ => match parse_action(cmd, rest) {
                Ok(a) => s.act(a).await,
                Err(e) => Err(e),
            },
        };
        match result {
            Ok(out) => println!("{out}"),
            Err(e) => eprintln!("error: {e:#}"),
        }
    }
    s.session.backend.close().await;
    Ok(())
}

fn parse_action(cmd: &str, rest: &str) -> Result<Action> {
    let id_and_text = || -> Result<(u32, String)> {
        let (id, text) = rest.split_once(' ').unwrap_or((rest, ""));
        Ok((id.trim_matches(|c| c == '[' || c == ']').parse().context("expected an element number")?, text.to_string()))
    };
    Ok(match cmd {
        "go" | "open" | "goto" => Action::Navigate { url: rest.to_string() },
        "click" => Action::Click { id: id_and_text()?.0 },
        "type" => {
            let (id, text) = id_and_text()?;
            Action::Type { id, text, submit: false }
        }
        "submit" => {
            let (id, text) = id_and_text()?;
            Action::Type { id, text, submit: true }
        }
        "select" => {
            let (id, value) = id_and_text()?;
            Action::Select { id, value }
        }
        "upload" => {
            let (id, files) = id_and_text()?;
            let paths = split_paths(&files);
            let full = b4ai_guard::files::check_upload(&paths)?;
            Action::Upload { id, paths: full.iter().map(|p| p.to_string_lossy().into_owned()).collect() }
        }
        "press" => Action::Press { key: rest.to_string() },
        "scroll" => Action::Scroll { dir: rest.parse()? },
        "back" => Action::Back,
        "forward" => Action::Forward,
        "reload" => Action::Reload,
        "tab" => Action::SwitchTab { index: rest.parse().context("expected a tab number")? },
        "closetab" => Action::CloseTab {
            index: if rest.is_empty() { None } else { Some(rest.parse().context("expected a tab number")?) },
        },
        other => bail!("unknown command '{other}' (type help)"),
    })
}

/// File paths separated by spaces; a path with spaces goes in quotes.
fn split_paths(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quote = None;
    let mut started = false;
    for c in text.chars() {
        match (quote, c) {
            (None, '"' | '\'') => {
                quote = Some(c);
                started = true;
            }
            (Some(q), _) if c == q => quote = None,
            (None, c) if c.is_whitespace() => {
                if started {
                    out.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            _ => {
                cur.push(c);
                started = true;
            }
        }
    }
    if started {
        out.push(cur);
    }
    out
}

/// `shot [phone|tablet|desktop|WIDTH] [full] [file.jpg]`.
fn shot_args(rest: &str) -> Result<(ShotOptions, String)> {
    let mut opts = ShotOptions::default();
    let mut file = "screenshot.jpg".to_string();
    for word in rest.split_whitespace() {
        if word == "full" {
            opts.full_page = true;
        } else if let Some(screen) = Screen::named(word) {
            opts.screen = Some(screen);
        } else if let Ok(width) = word.parse::<u32>() {
            opts.screen = Some(Screen::width(width)?);
        } else {
            file = word.to_string();
        }
    }
    Ok((opts, file))
}

/// Saves `file`, or `file`, `file-2`... for a full page.
fn save_shots(file: &str, shots: &Screenshots) -> Result<String> {
    let (stem, ext) = file.rsplit_once('.').unwrap_or((file, "jpg"));
    let mut saved = Vec::new();
    for (i, jpeg) in shots.images.iter().enumerate() {
        let name = if i == 0 { format!("{stem}.{ext}") } else { format!("{stem}-{}.{ext}", i + 1) };
        std::fs::write(&name, jpeg)?;
        saved.push(name);
    }
    Ok(format!("{}\nsaved {}", shots.note, saved.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_with_spaces_in_quotes() {
        assert_eq!(
            super::split_paths(r#"a.pdf  "/tmp/my file.pdf" '~/b c.png'"#),
            ["a.pdf", "/tmp/my file.pdf", "~/b c.png"]
        );
    }

    #[test]
    fn shot_command() {
        let (o, f) = shot_args("").unwrap();
        assert!(o.screen.is_none() && !o.full_page && f == "screenshot.jpg");
        let (o, f) = shot_args("tablet full home.jpg").unwrap();
        assert!(o.screen == Some(Screen::TABLET) && o.full_page && f == "home.jpg");
        let (o, _) = shot_args("500").unwrap();
        assert_eq!(o.screen.map(|s| (s.width, s.mobile)), Some((500, true)));
        assert!(shot_args("10").is_err());
    }
}
