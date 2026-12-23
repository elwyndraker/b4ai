//! The engine-independent agent layer.
//!
//! Everything an agent sees goes through here. Engines (Chromium today,
//! lighter engines later) only implement [`Backend`].

mod diff;
mod identity;
pub mod script;
mod session;
mod wallet;

pub use diff::diff_snapshots;
pub use identity::RequestSigner;
pub use session::Session;
pub use wallet::{BoxFuture, PaidHeader, PaymentRequired, WalletProvider};

use anyhow::Result;
use serde::Deserialize;

/// What an action would touch, gathered before it runs so the safety layer
/// can decide whether to allow it or ask a human first.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ActionFacts {
    /// The page the action happens on.
    pub page_url: String,
    /// Where the action leads, when known (navigation target, link href,
    /// form destination).
    #[serde(default)]
    pub destination: Option<String>,
    /// The element acted on, if any.
    #[serde(default)]
    pub target: Option<TargetFacts>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct TargetFacts {
    pub role: String,
    pub name: String,
    /// Its place among elements with the same role and name, from 0.
    #[serde(default)]
    pub nth: u32,
    /// The action submits a form (submit button, or Enter in a form field).
    #[serde(default)]
    pub submits: bool,
    /// The element itself is a password field.
    #[serde(default)]
    pub is_password: bool,
    /// The form around the element has a password field / payment-card fields.
    #[serde(default)]
    pub form_has_password: bool,
    #[serde(default)]
    pub form_has_card: bool,
}

/// The sign-in fields found on the page, so a saved login can be filled in
/// without the AI ever seeing the password. Each field is an element number.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct LoginForm {
    /// The address of the frame the fields are in. A saved login is only
    /// filled into the site it was saved for.
    pub url: String,
    #[serde(default)]
    pub username: Option<u32>,
    #[serde(default)]
    pub password: Option<u32>,
    /// A one-time code field (two-step verification).
    #[serde(default)]
    pub code: Option<u32>,
    /// The button that sends the form, if there is one.
    #[serde(default)]
    pub submit: Option<u32>,
}

/// Turn what an agent typed ("example.com", "localhost:3000") into a full URL.
pub fn normalize_url(url: &str) -> String {
    let u = url.trim();
    if u.contains("://") || u.starts_with("about:") || u.starts_with("data:") {
        u.to_string()
    } else if u.starts_with("localhost") || u.starts_with("127.0.0.1") {
        format!("http://{u}")
    } else {
        format!("https://{u}")
    }
}

/// What a snapshot should contain.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Page text plus numbered interactive elements, in reading order.
    #[default]
    Full,
    /// Choose a compact view from the current document.
    Auto,
    /// Only headings and interactive elements: the cheapest way to act.
    Act,
    /// Only the main content as plain text, no element numbers.
    Read,
    /// Structured data as JSON: tables, repeated items (products, search
    /// results) and the page's schema.org metadata.
    Extract,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Auto => "auto",
            Mode::Full => "full",
            Mode::Act => "act",
            Mode::Read => "read",
            Mode::Extract => "extract",
        }
    }
}

impl std::str::FromStr for Mode {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        match s {
            "full" | "" => Ok(Mode::Full),
            "auto" => Ok(Mode::Auto),
            "act" => Ok(Mode::Act),
            "read" => Ok(Mode::Read),
            "extract" => Ok(Mode::Extract),
            other => anyhow::bail!("unknown mode '{other}' (use auto, full, act, read or extract)"),
        }
    }
}

/// A compact, text-only view of a page.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Snapshot {
    /// A new browser or frame tree must never be compared with the old one.
    #[serde(skip)]
    pub reset: bool,
    pub url: String,
    pub title: String,
    /// One line per text block or interactive element.
    pub body: String,
    /// Number of interactive elements listed.
    pub elements: usize,
    /// Text blocks that were rendered but invisible to a human (possible
    /// prompt injection), and were left out.
    pub hidden_removed: usize,
    /// The page was longer than the size limit and was cut.
    pub truncated: bool,
    /// Open tabs, one line each, when there is more than one.
    #[serde(default)]
    pub tabs: Vec<String>,
    /// Things the browser did on its own (closed a cookie banner, switched
    /// to a new tab...), shown with the result.
    #[serde(default)]
    pub notices: Vec<String>,
    /// Ads, trackers and annoyances blocked or hidden on this page.
    #[serde(default)]
    pub blocked: usize,
    /// Replaces the element count in the closing line (extract mode).
    #[serde(default)]
    pub summary: Option<String>,
}

impl Snapshot {
    pub fn render(&self) -> String {
        let mut out = String::new();
        for n in &self.notices {
            out.push_str(&format!("note: {n}\n"));
        }
        if self.tabs.len() > 1 {
            out.push_str(&format!("tabs: {}\n", self.tabs.join(" · ")));
        }
        out.push_str(&format!("url: {}\ntitle: {}\n\n{}\n", self.url, self.title, self.body.trim_end()));
        let mut notes = vec![self.summary.clone().unwrap_or_else(|| format!("{} elements", self.elements))];
        if self.hidden_removed > 0 {
            notes.push(format!("{} hidden text blocks removed", self.hidden_removed));
        }
        if self.blocked > 0 {
            notes.push(format!("{} ads/trackers blocked", self.blocked));
        }
        if self.truncated {
            notes.push("truncated: page is longer than the size limit".into());
        }
        out.push_str(&format!("\n({})\n", notes.join(" · ")));
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollDir {
    Up,
    Down,
    Top,
    Bottom,
}

impl std::str::FromStr for ScrollDir {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        match s {
            "up" => Ok(Self::Up),
            "down" | "" => Ok(Self::Down),
            "top" => Ok(Self::Top),
            "bottom" => Ok(Self::Bottom),
            other => anyhow::bail!("unknown scroll direction '{other}' (use up, down, top or bottom)"),
        }
    }
}

/// Something the agent asks the browser to do.
#[derive(Clone, Debug)]
pub enum Action {
    Navigate {
        url: String,
    },
    Click {
        id: u32,
    },
    Type {
        id: u32,
        text: String,
        submit: bool,
    },
    Select {
        id: u32,
        value: String,
    },
    /// Put local files in a file upload field. Paths are absolute.
    Upload {
        id: u32,
        paths: Vec<String>,
    },
    Press {
        key: String,
    },
    Scroll {
        dir: ScrollDir,
    },
    Back,
    Forward,
    Reload,
    /// Switch to tab number `index` (1-based, as listed in `tabs:`).
    SwitchTab {
        index: usize,
    },
    /// Close tab number `index`, or the current tab.
    CloseTab {
        index: Option<usize>,
    },
}

impl Action {
    /// Short past-tense description shown before the result.
    pub fn describe(&self) -> String {
        match self {
            Action::Navigate { url } => format!("opened {url}"),
            Action::Click { id } => format!("clicked [{id}]"),
            Action::Type { id, submit, .. } => {
                format!("typed into [{id}]{}", if *submit { " and pressed Enter" } else { "" })
            }
            Action::Select { id, value } => format!("selected \"{value}\" in [{id}]"),
            Action::Upload { id, paths } => {
                let names: Vec<_> = paths.iter().map(|p| file_name(p)).collect();
                format!("chose {} for upload in [{id}]", names.join(", "))
            }
            Action::Press { key } => format!("pressed {key}"),
            Action::Scroll { dir } => format!("scrolled {dir:?}").to_lowercase(),
            Action::Back => "went back".into(),
            Action::Forward => "went forward".into(),
            Action::Reload => "reloaded".into(),
            Action::SwitchTab { index } => format!("switched to tab {index}"),
            Action::CloseTab { index: Some(i) } => format!("closed tab {i}"),
            Action::CloseTab { index: None } => "closed the tab".into(),
        }
    }
}

/// The last part of a path, for messages: "report.pdf".
pub fn file_name(path: &str) -> String {
    std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
}

/// An engine that can load and drive pages. Implemented by `b4ai-chromium`
/// today; lighter engines plug in here later.
#[allow(async_fn_in_trait)]
pub trait Backend {
    /// Identity of the live tab, document and URL. Batches cannot cross this boundary.
    async fn batch_context(&mut self, _action: Option<&Action>) -> Result<String> {
        anyhow::bail!("this backend does not support batches")
    }
    async fn perform(&mut self, action: &Action) -> Result<()>;
    /// Describe what `action` would touch, without doing it.
    async fn inspect(&mut self, action: &Action) -> Result<ActionFacts>;
    async fn snapshot(&mut self, mode: Mode, max_chars: usize) -> Result<Snapshot>;
    /// JPEG screenshots, for visual checks only: the viewport, or the whole
    /// page as several viewport-sized pictures, at an optional screen size.
    async fn screenshot(&mut self, opts: &ShotOptions) -> Result<Screenshots>;
    /// The number of the element a recorded step names, if it is on the page.
    async fn locate(&mut self, _on: &script::Locator) -> Result<Option<u32>> {
        anyhow::bail!("this backend cannot repeat recorded steps")
    }
    /// The sign-in fields on the current page, if any. Engines that can't
    /// find them say there are none.
    async fn login_form(&mut self) -> Result<Option<LoginForm>> {
        Ok(None)
    }
}

/// A screen size to look at a page with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Screen {
    pub width: u32,
    pub height: u32,
    /// Phone or tablet: honours `<meta name="viewport">` like a mobile browser.
    pub mobile: bool,
}

impl Screen {
    pub const PHONE: Screen = Screen { width: 390, height: 844, mobile: true };
    pub const TABLET: Screen = Screen { width: 768, height: 1024, mobile: true };
    pub const DESKTOP: Screen = Screen { width: 1280, height: 900, mobile: false };

    /// `phone`, `tablet` or `desktop`.
    pub fn named(name: &str) -> Option<Screen> {
        match name.to_ascii_lowercase().as_str() {
            "phone" | "mobile" => Some(Self::PHONE),
            "tablet" => Some(Self::TABLET),
            "desktop" => Some(Self::DESKTOP),
            _ => None,
        }
    }

    /// "phone 390x844", or "1024x900" for a custom size.
    pub fn label(&self) -> String {
        let name = match *self {
            Self::PHONE => "phone ",
            Self::TABLET => "tablet ",
            Self::DESKTOP => "desktop ",
            _ => "",
        };
        format!("{name}{}x{}", self.width, self.height)
    }

    /// A custom width (320 to 3840 pixels), with a height and mobile mode to match.
    pub fn width(width: u32) -> Result<Screen> {
        if !(320..=3840).contains(&width) {
            anyhow::bail!("width must be between 320 and 3840 pixels, not {width}");
        }
        let base = if width < 600 {
            Self::PHONE
        } else if width < 1024 {
            Self::TABLET
        } else {
            Self::DESKTOP
        };
        Ok(Screen { width, ..base })
    }
}

/// What `Backend::screenshot` takes.
#[derive(Debug, Clone, Copy, Default)]
pub struct ShotOptions {
    /// Look at the page at this size, then go back to the normal size. `None`: as it is.
    pub screen: Option<Screen>,
    /// The whole page, top to bottom, as up to `max_screens` viewport-sized pictures.
    pub full_page: bool,
    /// Most pictures for a full page (1 to 10; 0 means the default, 4).
    pub max_screens: u32,
}

impl ShotOptions {
    pub const DEFAULT_SCREENS: u32 = 4;
    pub const MAX_SCREENS: u32 = 10;

    pub fn screens(&self) -> u32 {
        match self.max_screens {
            0 => Self::DEFAULT_SCREENS,
            n => n.min(Self::MAX_SCREENS),
        }
    }
}

/// The pictures from `Backend::screenshot`, and a line saying what they show.
#[derive(Debug, Clone)]
pub struct Screenshots {
    /// JPEG images, top to bottom.
    pub images: Vec<Vec<u8>>,
    /// E.g. "phone 390x844: screens 1-4 of 7 (the page is 5,880 px tall)".
    pub note: String,
}
