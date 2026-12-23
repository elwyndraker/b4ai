//! Saving a session's steps, and repeating them without an AI. Every step
//! goes through the same policy and approvals as when an agent does it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use b4ai_chromium::ChromiumBackend;
use b4ai_core::script::{Locator, SCRIPT_VERSION, Script, Step};
use b4ai_core::{Action, Backend};
use b4ai_guard::Guarded;

/// How long a step waits for its element to appear.
const FIND_TIMEOUT: Duration = Duration::from_secs(10);

/// Where scripts saved by name live. Agents can only save and run here.
fn named(name: &str) -> Result<PathBuf> {
    let ok =
        !name.is_empty() && name.len() <= 64 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    anyhow::ensure!(ok, "a script name is 1 to 64 letters, digits, - or _");
    let dir = b4ai_guard::data_dir().context("cannot find a data directory (set B4AI_DATA_DIR)")?;
    Ok(dir.join("scripts").join(format!("{name}.json")))
}

pub fn save_named(name: &str, steps: &[Step]) -> Result<String> {
    let path = named(name)?;
    std::fs::create_dir_all(path.parent().expect("has a folder"))?;
    save(&path, steps)
}

pub fn load_named(name: &str) -> Result<Script> {
    load(&named(name)?)
}

/// `b4ai run`: a file, or the name of a saved script.
pub fn load_any(what: &str) -> Result<Script> {
    let path = Path::new(what);
    if path.is_file() {
        load(path)
    } else {
        load_named(what).with_context(|| format!("no script file or saved script '{what}'"))
    }
}

pub fn save(path: &Path, steps: &[Step]) -> Result<String> {
    anyhow::ensure!(!steps.is_empty(), "nothing to save yet: no steps have been done");
    let script = Script::new(steps.to_vec());
    // Typed text can be private, so only the user can read the file.
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let file = opts.open(path).with_context(|| format!("writing {}", path.display()))?;
    serde_json::to_writer_pretty(file, &script)?;
    let vars = script.variables();
    let needs = if vars.is_empty() {
        String::new()
    } else {
        format!(". Not saved, give them when it runs: {}", vars.join(", "))
    };
    Ok(format!("saved {} steps to {}{needs}", script.steps.len(), path.display()))
}

fn load(path: &Path) -> Result<Script> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let script: Script = serde_json::from_str(&text).with_context(|| format!("{} is not a script", path.display()))?;
    anyhow::ensure!(
        script.version == SCRIPT_VERSION,
        "this script is version {}, and this b4AI runs version {SCRIPT_VERSION}",
        script.version
    );
    Ok(script)
}

fn fill(text: &str, vars: &HashMap<String, String>) -> String {
    // One pass, so a value that itself holds {{...}} is left as it is.
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("{{") {
        out.push_str(before);
        match after.split_once("}}") {
            Some((name, tail)) if vars.contains_key(name) => {
                out.push_str(&vars[name]);
                rest = tail;
            }
            _ => {
                out.push_str("{{");
                rest = after;
            }
        }
    }
    out + rest
}

async fn find(s: &mut Guarded<ChromiumBackend>, on: &Locator) -> Result<u32> {
    let start = Instant::now();
    loop {
        if let Some(id) = s.session.backend.locate(on).await? {
            return Ok(id);
        }
        if start.elapsed() > FIND_TIMEOUT {
            bail!("there is no {} \"{}\" on the page (the site may have changed)", on.role, on.name);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Do every step. Stops at the first one that fails, and never repeats one.
/// Returns what the last step reported.
pub async fn run(
    s: &mut Guarded<ChromiumBackend>,
    script: &Script,
    vars: &HashMap<String, String>,
    passphrase: fn() -> Result<zeroize::Zeroizing<String>>,
) -> Result<String> {
    let missing: Vec<_> = script.variables().into_iter().filter(|v| !vars.contains_key(v)).collect();
    anyhow::ensure!(missing.is_empty(), "this script needs values for: {}", missing.join(", "));
    let total = script.steps.len();
    let mut last = String::new();
    for (i, step) in script.steps.iter().enumerate() {
        last = one(s, step, vars, passphrase)
            .await
            .with_context(|| format!("stopped at step {} of {total} ({i} done)", i + 1))?;
    }
    Ok(last)
}

async fn one(
    s: &mut Guarded<ChromiumBackend>,
    step: &Step,
    vars: &HashMap<String, String>,
    passphrase: fn() -> Result<zeroize::Zeroizing<String>>,
) -> Result<String> {
    let action = match step {
        Step::Login => {
            let vault = b4ai_vault::Vault::open()?.unlock(passphrase)?;
            return log_in(s, &vault).await;
        }
        Step::Open { url } => Action::Navigate { url: fill(url, vars) },
        Step::Click { on } => Action::Click { id: find(s, on).await? },
        Step::Type { on, text, submit } => {
            Action::Type { id: find(s, on).await?, text: fill(text, vars), submit: *submit }
        }
        Step::Select { on, value } => Action::Select { id: find(s, on).await?, value: fill(value, vars) },
        Step::Upload { on, files } => {
            let files: Vec<String> = files.iter().map(|f| fill(f, vars)).collect();
            let full = b4ai_guard::files::check_upload(&files)?;
            Action::Upload {
                id: find(s, on).await?,
                paths: full.iter().map(|p| p.to_string_lossy().into_owned()).collect(),
            }
        }
        Step::Press { key } => Action::Press { key: key.clone() },
        Step::Scroll { to } => Action::Scroll { dir: to.parse()? },
        Step::Back => Action::Back,
        Step::Forward => Action::Forward,
        Step::Reload => Action::Reload,
        Step::SwitchTab { tab } => Action::SwitchTab { index: *tab },
        Step::CloseTab { tab } => Action::CloseTab { index: *tab },
    };
    s.act(action).await
}

/// Sign in with the saved login, and remember that as a step.
pub async fn log_in(s: &mut Guarded<ChromiumBackend>, vault: &b4ai_vault::Unlocked) -> Result<String> {
    let out = b4ai_vault::log_in(s, vault).await?;
    s.steps.push(Step::Login);
    Ok(out)
}

/// `name=value` pairs from the command line.
pub fn parse_vars(pairs: &[String]) -> Result<HashMap<String, String>> {
    pairs
        .iter()
        .map(|p| p.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())).context("expected --var name=value"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_in_the_scripts_folder() {
        for bad in ["", "../x", "a/b", "a.json", "~"] {
            assert!(named(bad).is_err(), "{bad}");
        }
        assert!(named("weekly-report_2").is_ok());
    }

    #[test]
    fn values_are_filled_in_once() {
        let vars = HashMap::from([("a".to_string(), "{{b}}".to_string()), ("b".to_string(), "x".to_string())]);
        assert_eq!(fill("{{a}} and {{b}}, {{c}} {{", &vars), "{{b}} and x, {{c}} {{");
    }
}

#[cfg(test)]
mod browser_tests {
    use super::*;

    const PAGE: &str = "data:text/html,<title>Shop</title><button onclick=\"t.textContent='first'\">Add</button>\
<button onclick=\"setTimeout(()=>{t.textContent='second';d.hidden=false},600)\">Add</button><p id=t>none</p>\
<div id=d hidden><input aria-label=Coupon><input type=password aria-label='Your PIN'></div>";

    /// Recorded in one browser, repeated in a fresh one: the right one of two
    /// same-named buttons, fields that appear late, and no password on disk.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_session_is_recorded_and_repeated() {
        let Some(args) = crate::test_args() else { return };
        let mut s = args.start(std::sync::Arc::new(b4ai_guard::AllowAll)).await.unwrap();
        s.act(Action::Navigate { url: PAGE.into() }).await.unwrap();
        s.act(Action::Click { id: 2 }).await.unwrap();
        s.session.backend.wait_for("text", "second", 5000).await.unwrap();
        s.observe(b4ai_core::Mode::Full).await.unwrap();
        s.act(Action::Type { id: 3, text: "SAVE10".into(), submit: false }).await.unwrap();
        s.act(Action::Type { id: 4, text: "0000hunter2".into(), submit: false }).await.unwrap();
        // A step that fails is not recorded.
        assert!(s.act(Action::Click { id: 99 }).await.is_err());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shop.json");
        let said = save(&path, &s.steps).unwrap();
        s.session.backend.close().await;
        assert!(said.contains("saved 4 steps") && said.contains("your_pin"), "{said}");
        assert!(!std::fs::read_to_string(&path).unwrap().contains("hunter2"));

        let script = load(&path).unwrap();
        let mut s = args.start(std::sync::Arc::new(b4ai_guard::AllowAll)).await.unwrap();
        let pass = || bail!("no vault here");
        let err = run(&mut s, &script, &HashMap::new(), pass).await.unwrap_err();
        assert!(err.to_string().contains("needs values for: your_pin"), "{err}");
        let vars = parse_vars(&["your_pin=1234".into()]).unwrap();
        run(&mut s, &script, &vars, pass).await.unwrap();
        let page = s.observe(b4ai_core::Mode::Full).await.unwrap();
        assert!(page.contains("second") && page.contains("SAVE10"), "{page}");
        let typed = s.session.backend.eval("document.querySelector('[type=password]').value").await.unwrap();
        assert_eq!(typed, "1234");
        s.session.backend.close().await;

        // Repeating a script does not get around approvals.
        let mut s = args.start(crate::no_human()).await.unwrap();
        let err = run(&mut s, &script, &vars, pass).await.unwrap_err();
        assert!(format!("{err:#}").contains("stopped at step 4 of 4 (3 done)"), "{err:#}");
        s.session.backend.close().await;
    }
}
