//! `b4ai serve`: a browser that existing Puppeteer and Playwright scripts
//! connect to. They speak to Chrome directly; b4AI sits beside them and keeps
//! blocking ads and the sites the policy blocks.

use anyhow::Result;
use b4ai_chromium::Served;

use crate::BrowserArgs;

pub async fn run(args: &BrowserArgs, port: u16) -> Result<()> {
    anyhow::ensure!(args.connect.is_none(), "--connect can't be used here: `serve` starts its own browser");
    let policy = args.policy()?;
    // No wallet: a script here could spend without anyone being asked.
    let served = Served::start(args.launch_options(), args.config(&policy, None), port).await?;
    eprintln!(
        "b4ai: browser ready on http://127.0.0.1:{port} (Ctrl+C stops it)\n  \
         Playwright: chromium.connectOverCDP('http://127.0.0.1:{port}')\n  \
         Puppeteer:  puppeteer.connect({{ browserURL: 'http://127.0.0.1:{port}' }})\n\
         Scripts have full control: approvals, hidden personal data and saved logins don't apply here."
    );
    let stop = crate::http::stop_signal();
    tokio::pin!(stop);
    loop {
        tokio::select! {
            _ = &mut stop => break,
            _ = served.closed() => {
                served.close().await;
                anyhow::bail!("the browser closed");
            }
            _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {
                for n in served.take_notices() {
                    eprintln!("b4ai: {n}");
                }
            }
        }
    }
    served.close().await;
    Ok(())
}
