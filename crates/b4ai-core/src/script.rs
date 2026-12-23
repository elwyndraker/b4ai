//! Recorded sessions: the steps of a task, saved so it can be repeated
//! without an AI.
//!
//! Element numbers only mean something while a page is open, so a step names
//! its element the way a person would: the second "Add to cart" button.

use serde::{Deserialize, Serialize};

use crate::{Action, ActionFacts};

pub const SCRIPT_VERSION: u32 = 1;
/// Most steps kept for one session.
pub const MAX_STEPS: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Locator {
    pub role: String,
    pub name: String,
    /// Which one, in page order, when several share the role and name.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub nth: u32,
    /// Inside an embedded frame from another site.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub framed: bool,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    Open {
        url: String,
    },
    Click {
        on: Locator,
    },
    /// `text` may hold `{{names}}`, given when the script runs.
    Type {
        on: Locator,
        text: String,
        #[serde(default)]
        submit: bool,
    },
    Select {
        on: Locator,
        value: String,
    },
    Upload {
        on: Locator,
        files: Vec<String>,
    },
    Press {
        key: String,
    },
    Scroll {
        to: String,
    },
    Back,
    Forward,
    Reload,
    SwitchTab {
        tab: usize,
    },
    CloseTab {
        #[serde(default)]
        tab: Option<usize>,
    },
    /// Sign in with the login saved in b4AI. Never holds the login itself.
    Login,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Script {
    pub version: u32,
    pub steps: Vec<Step>,
}

impl Script {
    pub fn new(steps: Vec<Step>) -> Self {
        Self { version: SCRIPT_VERSION, steps }
    }

    /// The `{{names}}` that need a value, in order.
    pub fn variables(&self) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for s in &self.steps {
            let texts = match s {
                Step::Type { text, .. } => vec![text],
                Step::Open { url } => vec![url],
                Step::Select { value, .. } => vec![value],
                Step::Upload { files, .. } => files.iter().collect(),
                _ => vec![],
            };
            for t in texts {
                for part in t.split("{{").skip(1) {
                    if let Some((name, _)) = part.split_once("}}")
                        && !out.iter().any(|o| o == name)
                    {
                        out.push(name.to_string());
                    }
                }
            }
        }
        out
    }
}

/// The step that repeats `action`. `secret`: the typed text must not be
/// written down, so a `{{name}}` takes its place.
pub fn step_for(action: &Action, facts: &ActionFacts, secret: bool) -> Option<Step> {
    let on = |id: u32| {
        let t = facts.target.as_ref()?;
        Some(Locator { role: t.role.clone(), name: t.name.clone(), nth: t.nth, framed: id >= 100_000 })
    };
    Some(match action {
        Action::Navigate { url } => Step::Open { url: url.clone() },
        Action::Click { id } => Step::Click { on: on(*id)? },
        Action::Type { id, text, submit } => {
            let on = on(*id)?;
            let text = if secret { format!("{{{{{}}}}}", variable_name(&on.name)) } else { text.clone() };
            Step::Type { on, text, submit: *submit }
        }
        Action::Select { id, value } => Step::Select { on: on(*id)?, value: value.clone() },
        Action::Upload { id, paths } => Step::Upload { on: on(*id)?, files: paths.clone() },
        Action::Press { key } => Step::Press { key: key.clone() },
        Action::Scroll { dir } => Step::Scroll { to: format!("{dir:?}").to_lowercase() },
        Action::Back => Step::Back,
        Action::Forward => Step::Forward,
        Action::Reload => Step::Reload,
        Action::SwitchTab { index } => Step::SwitchTab { tab: *index },
        Action::CloseTab { index } => Step::CloseTab { tab: *index },
    })
}

/// "Card number" -> "card_number".
fn variable_name(label: &str) -> String {
    let words: Vec<String> = label
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(3)
        .map(str::to_ascii_lowercase)
        .collect();
    if words.is_empty() { "secret".into() } else { words.join("_") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TargetFacts;

    #[test]
    fn secrets_become_variables() {
        let facts = ActionFacts {
            target: Some(TargetFacts {
                role: "input:password".into(),
                name: "Your password *".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let typed = Action::Type { id: 3, text: "hunter2".into(), submit: true };
        let script = Script::new(vec![step_for(&typed, &facts, true).unwrap()]);
        let json = serde_json::to_string(&script).unwrap();
        assert!(!json.contains("hunter2"), "{json}");
        assert_eq!(script.variables(), ["your_password"]);
        assert_eq!(serde_json::from_str::<Script>(&json).unwrap(), script);
    }
}
